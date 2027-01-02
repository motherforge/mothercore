use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

// One parameter per command-line option the `run` command takes.
#[allow(clippy::too_many_arguments)]
pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Option<Console>,
    stream_budget: Option<u64>,
    card_budget: Option<u64>,
    preload: bool,
    headless: bool,
    title_args: &[String],
) -> Result<()> {
    use std::sync::Arc;
    use mothercore_hle::{HleResolver, HostPolicy};
    use mothercore_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    if headless || preload {
        // SAFETY: at the start of the run, before any title thread, host window
        // or audio hook reads these: all title/host windows stay hidden and
        // controller haptics audio is disabled.
        unsafe {
            std::env::set_var("MOTHERCORE_HEADLESS", "1");
            std::env::set_var("MOTHERCORE_DS_HAPTICS", "0");
        }
        // Mute any audio session the title opens while hidden.
        mothercore_hle::modules::audio::mute_this_process();
    } else {
        // A shader preload of this executable muted its audio session, and that
        // mute is restored on later runs of the same executable: clear it once.
        mothercore_hle::modules::audio::unmute_this_process();
    }
    // A title that relaunched itself: the old process must be gone first.
    mothercore_hle::modules::lifecycle::wait_for_previous();
    // Shown until the title's first frame; an error below closes it on the way out.
    let _splash = execute.then(mothercore_gpu::splash::show);
    let cfg = mothercore_core::Config::load()?;
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = mothercore_loader::prepare(&original).with_context(|| format!("reading the game: {}", exe.display()))?;
    let original_hash = prepared.original_hash;
    let hash = prepared.original_hash.to_hex();
    let build = mothercore_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }
    mothercore_gpu::splash::step(mothercore_gpu::splash::Step::Preparing);
    if crate::system_heap() {
        println!("allocator      the system heap (MOTHERCORE_ALLOCATOR=mimalloc for mimalloc)");
    } else {
        match crate::purge_delay_set() {
            Some(ms) => println!("allocator      mimalloc (MOTHERCORE_ALLOCATOR), freed pages given back after {ms} ms (MOTHERCORE_MIMALLOC_PURGE_DELAY)"),
            None => println!("allocator      mimalloc (MOTHERCORE_ALLOCATOR), its own purge delay"),
        }
    }

    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = mothercore_hle::runtime::Title::from_manifest(&manifest);
    let settings = cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini");
    let keep = mothercore_hle::settings::layer_value(&settings, "keep_graphics_pipelines");
    let keep_env = std::env::var_os("MOTHERCORE_KEEP_GRAPHICS_PIPELINES");
    mothercore_hle::modules::d3d12x::configure_graphics_pipeline_residency(keep_graphics_pipelines(
        keep_env.as_deref(),
        keep.as_deref(),
    ));
    let images = cfg.cache_subdir("images")?;
    mothercore_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?, pipelines_dir(&cfg, &settings)?);
    // Our replacement shaders, before the title starts.
    mothercore_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // DirectStorage's decoded results, beside the translations.
    mothercore_hle::modules::dstorage::use_cache(cfg.cache_subdir("dstorage")?);
    // Keep an owner in this scope until the watchdog guard has joined its worker.
    let image = Arc::new(mothercore_loader::load(&prepared, &images)?);
    // The title's watchdog is fed while a draw or dispatch waits for its
    // pipeline (`mothercore_gpu::pipeline`, "wait for every pipeline").
    if let Some(heartbeat) = mothercore_loader::watchdog_heartbeat(image.base(), &original_hash) {
        mothercore_hle::modules::d3d12x::feed_watchdog_at(heartbeat);
    }

    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: one run's memory map).
    drop(prepared);
    mothercore_hle::runtime::set_main_image(image.base());
    mothercore_hle::runtime::set_image_path(image.base(), exe);
    mothercore_hle::modules::kernel::set_title_args(exe, title_args);
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    mothercore_hle::modules::files::mount_at('G', title_dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    mothercore_hle::modules::files::mount_at('T', &temp);
    mothercore_hle::runtime::set_title(mothercore_hle::runtime::Title { storage, ..title });
    // The command line's profile (bench/CLI override), else the shared `settings.ini`
    // `[layer] profile` key (also edited by F10 and the launcher), else the legacy
    // `settings.ini` console, else Series X.
    mothercore_hle::settings::console_from_command_line(console.is_some());
    let profile = match console {
        Some(Console::SeriesX) => mothercore_gpu::profile::Profile::SeriesX,
        Some(Console::SeriesS) => mothercore_gpu::profile::Profile::SeriesS,
        Some(Console::Ps5Pro) => mothercore_gpu::profile::Profile::Ps5Pro,
        Some(Console::Performance) => mothercore_gpu::profile::Profile::Performance,
        None => {
            let chosen = mothercore_hle::settings::chosen_profile(&settings)
                .or_else(|| std::env::var("MOTHERCORE_PROFILE").ok());
            chosen.map_or(mothercore_gpu::profile::Profile::SeriesX, |v| mothercore_gpu::profile::Profile::parse(&v))
        }
    };
    let env_gate = mothercore_gpu::profile::env_allow_gate_violations(
        std::env::var("MOTHERCORE_ALLOW_GATE_VIOLATIONS").ok().as_deref(),
    );
    let setting_gate = mothercore_hle::settings::shared_value(&settings, "allow_gate_violations").is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes")
    });
    // Retired: a variable or settings file left from an older version says so and changes nothing.
    if env_gate || setting_gate {
        tracing::warn!("allow_gate_violations is no longer supported and is ignored");
    }
    mothercore_gpu::profile::set(profile, false);
    mothercore_hle::console::set(profile.base_console());
    println!("console        {}", mothercore_hle::console::current().name());
    println!("profile        {} ({})", profile.label(), mothercore_gpu::profile::session_tag());
    tracing::info!(
        profile = profile.id(),
        gate_violations = mothercore_gpu::profile::gate_violations_active(),
        "profile: {} ({})",
        profile.label(),
        mothercore_gpu::profile::session_tag()
    );
    let non_parity = mothercore_gpu::profile::active_non_parity_switches();
    if !non_parity.is_empty() {
        let switches = non_parity.join(", ");
        println!("non-parity     {switches}");
        tracing::warn!(switches, "non-parity: this run's results are not comparable, a gate is relaxed by");
    }
    mothercore_hle::cardmem::ask(card_budget.map(|mb| mb << 20));
    let dlls = mothercore_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        mothercore_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    // The title's Bink exports go through the movie skipper when
    // MOTHERCORE_SKIP_BINK / MOTHERCORE_SKIP_INTRO ask for it (bound as before otherwise).
    let with_dlls = mothercore_hle::modules::bink::SkipMovies { inner: &with_dlls };
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }

    // Native PlayStation button prompts (Cross / Circle / Square / Triangle / L1-R2 / Touchpad)
    // and PC Keyboard key-cap prompts:
    //   MOTHERCORE_PROMPTS=auto (default):
    //     MOTHERCORE_CONTROLS=auto: follow the last device used, prompts already on
    //       screen included (key caps after a key or the mouse; PlayStation
    //       symbols after a DualSense/DS4; Nintendo labels after a Switch Pro
    //       or paired Joy-Con; stock Xbox prompts after another pad). Until
    //       anything is used, as below.
    //     otherwise, chosen once at start:
    //       MOTHERCORE_CONTROLS=mnk                      -> keyboard key caps
    //       a DualSense/DS4 pad is connected       -> PlayStation prompts
    //       MOTHERCORE_CONTROLS=pad, or an XInput pad    -> stock Xbox prompts
    //       no controller at all                   -> keyboard key caps
    //   MOTHERCORE_PROMPTS=playstation|ps|dualsense: force PlayStation prompts
    //   MOTHERCORE_PROMPTS=keys|keycaps|keyboard|kb: force PC keyboard key-cap prompts
    //   MOTHERCORE_PROMPTS=nintendo|switch|switch-pro: force Nintendo labels
    //   MOTHERCORE_PROMPTS=xbox: keep stock Xbox prompts
    {
        use mothercore_game::prompts::Style;
        let asked = prompts_asked(std::env::var_os("MOTHERCORE_PROMPTS").as_deref());
        let at_start = match asked {
            PromptsAsked::Auto => auto_prompt_style(),
            PromptsAsked::Xbox => None,
            PromptsAsked::Forced(style) => Some(style),
        };
        let live = asked == PromptsAsked::Auto
            && mothercore_hle::modules::gameinput::mouse::controls_mode()
                == mothercore_hle::modules::gameinput::mouse::ControlsMode::Auto;
        let plan: Option<(Vec<Style>, mothercore_game::prompts::hook::Pick, &str)> = if live {
            Some((
                vec![Style::KeyCaps, Style::PlayStation, Style::Nintendo],
                Box::new(move || {
                    follow_last_input(mothercore_hle::modules::gameinput::last_input(), at_start)
                }),
                "Following the last device used",
            ))
        } else {
            at_start.map(|style| {
                let label = match style {
                    Style::PlayStation => "PlayStation symbols",
                    Style::Nintendo => "Nintendo labels",
                    Style::KeyCaps => "Keyboard key caps",
                };
                let pick: mothercore_game::prompts::hook::Pick = Box::new(move || Some(style));
                (vec![style], pick, label)
            })
        };
        if let Some((styles, pick, label)) = plan {
            if styles.contains(&Style::KeyCaps)
                && mothercore_hle::modules::gameinput::mouse::mnk_enabled()
            {
                mothercore_game::prompts::use_bound_keys(
                    mothercore_hle::modules::gameinput::mouse::bound_keys(),
                );
            }

            if let Some(b) = build {
                match unsafe { mothercore_game::prompts::hook::install(&image, b.key_prompts, styles, pick) } {
                    Ok(()) => println!("prompts        {label}: hook placed"),
                    Err(refused) => println!("prompts        {label}: {refused}"),
                }
            }
        }
        mothercore_hle::modules::gameinput::install_dualsense_triggers();
    }
    // Reserve a virtual-only cushion below 4 GiB before the host D3D12 device
    // (e.g. AMD `amdxc64.dll`) is created, so the title's 32-bit descriptor
    // heap reservation always fits.
    mothercore_hle::modules::xmem::reserve_low4g_cushion();
    // Release DualSense adaptive triggers and stop pad rumble if `run` returns
    // normally or unwinds after startup.
    struct PadReleaseGuard;
    impl Drop for PadReleaseGuard {
        fn drop(&mut self) {
            mothercore_hle::modules::gameinput::shutdown();
        }
    }
    let _pad_release = PadReleaseGuard;
    // Which processors title threads run on, before anything starts one.
    mothercore_hle::modules::placement::start();
    // The settings file before the hooks that read it.
    mothercore_hle::settings::load(mothercore_hle::runtime::title().settings_file());
    // Shared overlay settings (`settings.ini` `[layer]`): Full/classic, Medium/wide,
    // Small/mini, and whether the overlay shows at start.
    let overlay_style = mothercore_hle::settings::shared_value(&settings, "overlay_style");
    let perf_overlay = mothercore_hle::settings::shared_value(&settings, "perf_overlay");
    mothercore_gpu::overlay::perf::configure(overlay_style.as_deref(), perf_overlay.as_deref());
    if let Some(res) = mothercore_hle::settings::requested_resolution() {
        let series_s = profile.base_console() == mothercore_gpu::console::Console::SeriesS;
        // Wider than 16:9 (21:9, 32:9): the title's mode and its HUD set up for
        // that output (`ultrawide_output`); a 16:9 size only resizes the UI pool,
        // and a wide one through that path stopped at the title's assert
        // (2560x1080, uw1).
        if u64::from(res.0) * 9 > u64::from(res.1) * 16 {
            let legacy = if mothercore_hle::modules::d3d12x::virtual_hud() {
                anyhow::ensure!(!series_s, "experimental virtual HUD requires Series X");
                let size = mothercore_hle::modules::d3d12x::selected_virtual_size(res)
                    .context("HUD dimensions exceed supported texture limits")?;
                crate::hud_virtual::install(image.base(), &hash, &original, res)?;
                size
            } else {
                (3840, 2160)
            };
            // SAFETY: the mapped image is live and no title thread has started.
            match unsafe { crate::hooks::ultrawide_output(&hash, image.base(), series_s, res, legacy) } {
                Ok(()) => {
                    let _ = mothercore_core::NATIVE_OUTPUT.set(res);
                    println!("resolution     native SDR display mode {}x{}", res.0, res.1);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "retail ultrawide patch skipped; falling back to pattern-based mothercore-ultrawide");
                    mothercore_ultrawide::defer_until_image_ready();
                    let uw_dir = temp.parent().unwrap_or(temp.as_path()).to_path_buf();
                    let game_dir = exe.parent().map(Path::to_path_buf);
                    let _started = mothercore_ultrawide::start_at(uw_dir, game_dir, Some(res));
                    // SAFETY: the mapped image is live and no title thread has started.
                    unsafe { mothercore_ultrawide::apply_now(image.base()) }
                        .context("pattern-based ultrawide fallback failed")?;
                    let settled = mothercore_ultrawide::settle();
                    let _ = mothercore_core::NATIVE_OUTPUT.set(res);
                    println!(
                        "resolution     ultrawide {}x{} via pattern patcher (settled={settled})",
                        res.0, res.1
                    );
                }
            }
        } else {
            crate::hooks::ui_pool_for_resolution(&hash, image.base(), series_s, res);
        }
    } else if profile.base_console() == mothercore_gpu::console::Console::SeriesS {
        mothercore_hle::modules::d3d12x::set_default_present_cap(1920, 1080);
    }
    drop(original);
    mothercore_loader::report_crashes();
    // The run before ended in a host GPU failure, or stopped with work on the card and did not get
    // over it: device-removed data on for this one, so that a failure again comes with the commands
    // the card stood in (players send logs; few know the variable). Once for each: it slows the run,
    // and a run that ends well writes no entry that would turn it off again.
    let crashes = temp.with_file_name("crashes.log");
    let stalls = temp.with_file_name("gpu-stall.log");
    let armed = temp.with_file_name("dred-armed.txt");
    let read = |file: &Path| std::fs::read_to_string(file).unwrap_or_default();
    if std::env::var_os("MOTHERCORE_D3D12_DRED").is_none()
        && let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        && let Some((why, entries)) = arms_dred(&read(&crashes), &read(&stalls), &read(&armed), now.as_secs())
    {
        // Not kept, the failure would be a new one at every start.
        match std::fs::write(&armed, entries) {
            Ok(()) => {
                mothercore_gpu::dred_after_crash();
                println!("crashes       the last run {why}: device-removed data is on for this run only, which slows it (MOTHERCORE_D3D12_DRED=0 turns it off)");
            }
            Err(e) => println!(
                "crashes       the last run {why}: device-removed data stays off, {} cannot be written ({e}); MOTHERCORE_D3D12_DRED=1 turns it on",
                armed.display()
            ),
        }
    }
    mothercore_gpu::stall_log_to(stalls);
    mothercore_loader::log_crashes_to(crashes);
    mothercore_hle::modules::kernel::report_host_aborts();
    mothercore_hle::runtime::use_console_timers();
    if let Some(class) = mothercore_hle::runtime::use_game_priority() {
        println!("priority      the process's priority class: {class} (MOTHERCORE_PRIORITY)");
    }
    // Every thread's stack when the title stops for good (the stall observer).
    mothercore_hle::modules::d3d12x::stacks_at_stall(mothercore_loader::dump_stacks);
    #[cfg(feature = "diagnostics")]
    diagnostics();
    // Before any hook: it aims the title's instructions at moved arrays, and a detour's copy of some would not follow.
    crate::subrender::recording_threads(&hash, image.base());
    // SAFETY: the image is mapped and its threads have not started.
    unsafe { mothercore_hle::joinwake::install(&hash, image.base()) };
    // SAFETY: the same.
    unsafe { mothercore_hle::occlusion::install(&hash, image.base()) };
    if mothercore_loader::enable_parachute_guard(&hash, image.base()) {
        tracing::info!("loader: parachute crash guard enabled");
    }
    bvh_builder(&image, &hash)?;
    crate::hooks::constant_uploads(&hash, image.base());
    crate::hooks::fence_wait(&hash, image.base());
    crate::hooks::audio_mix_unlock(&hash, image.base());
    crate::hooks::spatial_audio_init(&hash, image.base());
    if !crate::hooks::capacities(&hash, image.base()) && profile.base_console() == mothercore_gpu::console::Console::SeriesS {
        mothercore_hle::settings::series_s_no_room();
    }
    crate::hooks::range_allocator(&hash, image.base());
    crate::pieces::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::stream_pager(&hash, image.base(), stream_budget.map(|mb| mb << 20)).map_err(anyhow::Error::msg)?;
    crate::mips::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::streamed_final(&hash, image.base());
    crate::hooks::render_phases(&hash, image.base());
    crate::hooks::render_phases_create(&hash, image.base());
    crate::hooks::reflex(&hash, image.base());
    crate::hooks::global_tables(&hash, image.base());
    crate::hooks::descriptor_tables(&hash, image.base());
    crate::hooks::wcheap_final(&hash, image.base());
    crate::batchfill::install(&hash, image.base());
    #[cfg(all(target_feature = "avx2", target_feature = "fma", target_feature = "f16c"))]
    crate::rtgather::install(&hash, image.base());
    // After the other hooks, whose checks read the title's own bytes.
    zero_loops(&image);
    // A render scale named by the player, be it the default's own value: the
    // title's own upscaler follows it only then (`mothercore_gpu::dlss` `own_scale`).
    if std::env::var_os("MOTHERCORE_UPSCALER_SCALE").is_some_and(|v| !v.is_empty())
        || mothercore_hle::settings::layer_value(&mothercore_hle::runtime::title().settings_file(), "upscaler_mode")
            .is_some_and(|v| !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("default"))
    {
        mothercore_hle::dlss::scale_chosen();
    }
    dlss(&hash, &image)?;
    apply_denoiser_patches(&hash, image.base());
    if mothercore_hle::modules::d3d12x::virtual_hud()
        && let Some(mode) = mothercore_game::hooks::hooks(&hash).and_then(|hooks| hooks.upscaler_mode)
        && let Some(&output) = mothercore_core::NATIVE_OUTPUT.get()
        && crate::hooks::frame_reset_for_hud(image.base(), &mode)
    {
        crate::hud_virtual::configure_live(image.base(), image.base() + mode.reset_request, output);
    }
    crate::hooks::view_pool_free(&hash, image.base());
    crate::hooks::stream_band_choice(&hash, image.base());
    crate::hooks::settings(&hash, image.base());
    crate::hooks::lod_scale(&hash, image.base());
    crate::hooks::first_person(&hash, image.base());
    // The vignette switch (F10), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::screenfx::install(&hash, image.base()) };
    // The gameplay camera's field of view (F10), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::fov::install(&hash, image.base()) };
    crate::hooks::rain_height_range(&hash, image.base());
    // The stuck weather (the `weather_fix` option, supported build only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::weather::install(&hash, image.base(), image.info().size_of_image as usize) };
    // The mouse on the world map (supported build only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::mapmouse::install(image.base()) };
    // More render records, a spent element pool and the job batch contexts, before the title runs.
    crate::poolfix::install(&hash, image.base());
    crate::poolfull::install(&hash, image.base());
    crate::jobpool::install(&hash, image.base());
    crate::copyback::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    #[cfg(feature = "diagnostics")]
    crate::hooks::mip_counts(&hash, image.base());
    #[cfg(feature = "diagnostics")]
    crate::hooks::speech(&hash, image.base());
    crate::hooks::video_planes(&hash, image.base());
    crate::heap_events::heap_events(&hash, image.base());
    // Direct 1:1 mouse camera (`MOTHERCORE_MOUSE_CAMERA=direct`), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::mousehook::install(image.base()) };
    // Keyboard driving and the vehicle camera auto-center switch (both opt-in).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::vehicle::install(&hash, image.base()) };
    // The guard on the title's 16-bit record sets (supported build only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { mothercore_hle::recguard::install(&hash, image.base(), image.info().size_of_image as usize) };
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    mothercore_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // Keep the runtime and game executable images resident in RAM to prevent
    // mid-gameplay hard-fault stutters (0.1% low protection).
    #[cfg(windows)]
    let _image_residency = crate::image_residency::ImageResidency::lock(image.base());
    #[cfg(windows)]
    crate::image_residency::lock_d3d12_core();
    // Start only after setup succeeds, immediately before title code can run.
    // The guard joins its worker before the mapped image is released.
    let _title_watchdog = quiet_title_watchdog(image.base(), &original_hash);
    if preload {
        // `--preload-shaders`: the title runs only so its pipelines are found
        // and made. The hold is released at once (and kept released: the
        // listing may hold again), so the background makers drain the whole
        // queue into the on-disk cache instead of just what draws ask for.
        // Progress goes to stdout for the launcher; once nothing remains
        // queued the run leaves with code 0, blobs flushed.
        // SAFETY: before the title starts; no other thread reads the environment yet.
        unsafe { std::env::set_var("MOTHERCORE_PRELOAD", "1") };
        std::thread::spawn(|| {
            use std::io::Write as _;
            let mut last: Option<(u64, u64, u64)> = None;
            let mut drained = 0u32;
            loop {
                if mothercore_gpu::pipeline::holding_input() {
                    mothercore_gpu::pipeline::release_hold_for_preload();
                }
                let (compiled, total, remaining) = mothercore_gpu::pipeline::preload_progress();
                if last != Some((compiled, total, remaining)) {
                    last = Some((compiled, total, remaining));
                    println!("PRELOAD_PROGRESS compiled={compiled} total={total} remaining={remaining}");
                    let _ = std::io::stdout().flush();
                }
                if total > 0 && remaining == 0 {
                    drained += 1;
                    if drained >= 2 {
                        mothercore_gpu::pipeline::finish_preload();
                    }
                } else {
                    drained = 0;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });
    }
    mothercore_gpu::splash::step(mothercore_gpu::splash::Step::Starting);
    // SAFETY: imports are bound; from here on we run title code.
    let main =
        unsafe { image.clone().spawn_main(dlls, mothercore_hle::modules::placement::title_thread)? };
    mothercore_hle::playtime::track(&main, settings.with_file_name("playtime.txt"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !main.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let joined = if main.is_finished() {
        Some(main.join().map_err(|_| anyhow::anyhow!("title main thread panicked"))?)
    } else {
        None
    };
    mothercore_gpu::shutdown();
    drop(_title_watchdog);
    let code = match joined {
        Some(result) => result?,
        None => {
            tracing::warn!("title main thread did not exit within 2 s; continuing teardown");
            0
        }
    };
    println!("title exited with {code}");
    Ok(())
}

/// Whether this run gets device-removed data: what the last one did, and the
/// lines to keep as those it was turned on for. `crashes` is `crashes.log`'s
/// text, `stalls` that of `gpu-stall.log`, whose last entry is an open stall
/// if the run did not get over it (a hang Windows does not reset, `TdrLevel`
/// 0, leaves no crash entry); either may be empty. Both files' last entries
/// are kept, so that a stall and the failure it ended in count once.
fn arms_dred(crashes: &str, stalls: &str, armed: &str, now: u64) -> Option<(&'static str, String)> {
    let why = if new_entry(crashes, "host GPU failure", armed, now).is_some() {
        "ended in a host GPU failure"
    } else {
        new_entry(stalls, "GPU stall open", armed, now)?;
        "stopped with work on the GPU"
    };
    let last = |text: &str| text.lines().rfind(|l| l.starts_with(ENTRY)).map(|l| format!("{}\n", l.trim()));
    Some((why, [crashes, stalls].into_iter().filter_map(last).collect()))
}

/// How an entry of `crashes.log` and `gpu-stall.log` begins.
const ENTRY: &str = "unix time ";

/// The last entry of a log (`text`) if it `says` this, is of the last three
/// days (`now` in Unix seconds) and is none of `armed`, those device-removed
/// data was last turned on for, a line each. An entry starts with a line
/// `unix time <seconds>, process <id>`, which is what names it here; the line
/// after it says what happened.
fn new_entry<'a>(text: &'a str, says: &str, armed: &str, now: u64) -> Option<&'a str> {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().rposition(|l| l.starts_with(ENTRY))?;
    let when = lines[at]
        .strip_prefix(ENTRY)
        .and_then(|rest| rest.split(',').next())
        .and_then(|n| n.trim().parse::<u64>().ok());
    let said = lines.get(at + 1).is_some_and(|l| l.contains(says));
    let recent = when.is_some_and(|t| now.saturating_sub(t) <= 3 * 24 * 3600);
    let used = armed.lines().any(|l| l.trim() == lines[at].trim());
    (said && recent && !used).then_some(lines[at])
}

/// The folder compiled pipelines are kept in: `MOTHERCORE_PIPELINE_CACHE_DIR`,
/// else `pipeline_cache_dir` of the title's settings file (read here, before
/// the title starts), else the cache's `pipelines`. A folder asked for that
/// is inside the source tree or cannot be made is said once, and the
/// cache's is used.
fn pipelines_dir(cfg: &mothercore_core::Config, settings: &Path) -> Result<std::path::PathBuf> {
    use mothercore_core::config::{PipelinesFrom, cache_dir_at, pipelines_override};
    let setting = mothercore_hle::settings::layer_value(settings, "pipeline_cache_dir");
    let env = std::env::var_os("MOTHERCORE_PIPELINE_CACHE_DIR");
    if let Some((dir, from)) = pipelines_override(env.as_deref(), setting.as_deref()) {
        let by = match from {
            PipelinesFrom::Env => "MOTHERCORE_PIPELINE_CACHE_DIR".to_owned(),
            PipelinesFrom::Settings => format!("pipeline_cache_dir in {}", settings.display()),
        };
        match cache_dir_at(&dir) {
            Ok(dir) => {
                let fixed = from == PipelinesFrom::Env && pipelines_override(None, setting.as_deref()).is_some();
                println!(
                    "pipelines      kept in {} (from {by}){}",
                    dir.display(),
                    if fixed { "; fixed by the environment: pipeline_cache_dir (MOTHERCORE_PIPELINE_CACHE_DIR)" } else { "" }
                );
                return Ok(dir);
            }
            Err(e) => tracing::warn!(
                "pipeline cache: {} (from {by}) cannot be used ({e:#}); the cache's pipelines folder is used",
                dir.display()
            ),
        }
    }
    cfg.cache_subdir("pipelines")
}

/// Whether warmed graphics pipelines stay resident: `MOTHERCORE_KEEP_GRAPHICS_PIPELINES`
/// when set, else `keep_graphics_pipelines` in settings.ini. The variable is read
/// trimmed, as `MOTHERCORE_PRELOAD` is: cmd's `set MOTHERCORE_KEEP_GRAPHICS_PIPELINES=1 && ...`
/// leaves `1 `, which was read as off with no word. Any value but `0` or `1` is
/// still off, and is now said.
fn keep_graphics_pipelines(env: Option<&std::ffi::OsStr>, setting: Option<&str>) -> bool {
    let Some(value) = env else {
        return setting == Some("on");
    };
    match value.to_str().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => {
            tracing::warn!(
                value = ?value,
                "MOTHERCORE_KEEP_GRAPHICS_PIPELINES: not 0 or 1, graphics pipelines are not kept resident"
            );
            false
        }
    }
}

#[cfg(test)]
mod pipeline_residency_tests {
    use super::keep_graphics_pipelines;
    use std::ffi::OsStr;

    #[test]
    fn residency_is_opt_in_and_environment_overrides_the_settings_file() {
        assert!(!keep_graphics_pipelines(None, None));
        assert!(!keep_graphics_pipelines(None, Some("default")));
        assert!(!keep_graphics_pipelines(None, Some("off")));
        assert!(keep_graphics_pipelines(None, Some("on")));
        assert!(keep_graphics_pipelines(Some(OsStr::new("1")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("invalid")), Some("on")));
    }

    #[test]
    fn the_environment_value_is_read_trimmed() {
        // cmd's `set NAME=1 && mothercore ...` keeps the space before `&&`.
        assert!(keep_graphics_pipelines(Some(OsStr::new("1 ")), None));
        assert!(keep_graphics_pipelines(Some(OsStr::new(" 1\t")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0 ")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("11")), None));
    }
}

/// The title's calls into the console's ray-tracing structure builder
/// (`XboxBvhBuilder.dll`) go to `mothercore_gpu::bvh`, which answers the prebuild with the host's
/// sizes and the build, rehydrate and copy calls with host structures alone (the prebuild with
/// the DLL's own when the host has no ray tracing), and the title's structure memory is the
/// layer's buffers (`crate::hooks::bvh_memory`). Only if all four imports are there and both
/// memory functions are detoured; else no import is touched (a detour placed runs the function
/// as it was), and nothing builds the title's structures.
fn bvh_builder(image: &mothercore_loader::LoadedImage, hash: &str) -> Result<()> {
    use mothercore_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";
    let imports = [
        (PREBUILD, bvh::prebuild as *const () as usize),
        ("?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::build as *const () as usize),
        ("?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::rehydrate as *const () as usize),
        ("?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@", bvh::copy as *const () as usize),
    ];
    // All four first: one missing, or bound to nothing (the prebuild's is called without host
    // ray tracing), leaves every slot as it was.
    let bound = |symbol: &str| image.bound_import(DLL, symbol).is_some_and(|(_, at)| at != 0);
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!("hook: none for the ray-tracing structure builder: no bound import {missing}");
        return Ok(());
    }
    if !crate::hooks::bvh_memory(hash, image.base()) {
        tracing::warn!("hook: none for the ray-tracing structure builder: its structure memory's functions are not detoured");
        return Ok(());
    }
    let mut console_prebuild = 0;
    for (symbol, entry) in imports {
        let original = image.hook_import(DLL, symbol, entry)?;
        if symbol == PREBUILD {
            console_prebuild = original.unwrap_or(0);
        }
        tracing::debug!("hook: {symbol} (host ray tracing)");
    }
    bvh::now_hooked(console_prebuild);
    Ok(())
}

/// Tier 2 opt-in title RT denoiser patches (`title_denoisers` / `MOTHERCORE_TITLE_DENOISERS`),
/// applied once at startup before any title thread runs.
fn apply_denoiser_patches(hash: &str, base: usize) {
    let mode = mothercore_hle::settings::title_denoisers();
    if mode == 0 {
        return;
    }
    let Some(build) = mothercore_game::identify(hash) else {
        tracing::warn!(mode, "dlss: title_denoisers requested, but this build has no denoiser patches");
        return;
    };
    let label = match mode {
        1 => "reflections (spatial filters off)",
        2 => "reflections raw (spatial filters + reflection history off, GI preserved)",
        _ => "off (spatial filters + reflection/GI temporal history off)",
    };
    let mut applied = 0usize;
    let mut total = 0usize;
    let apply_slice = |patches: &[mothercore_game::CodePatch], applied: &mut usize, total: &mut usize| {
        for p in patches {
            *total += 1;
            // SAFETY: mapped title image; no title thread runs yet; bytes checked against `p.expect`.
            match unsafe { mothercore_loader::patch(base + p.rva, p.expect, p.write) } {
                Ok(()) => {
                    *applied += 1;
                    tracing::debug!(patch = p.name, rva = format_args!("{:#x}", p.rva), "dlss: applied title denoiser patch");
                }
                Err(err) => {
                    tracing::warn!(
                        patch = p.name,
                        rva = format_args!("{:#x}", p.rva),
                        error = %err,
                        "dlss: title denoiser patch mismatch, skipped"
                    );
                }
            }
        }
    };
    apply_slice(build.denoiser_filters, &mut applied, &mut total);
    if mode >= 2 {
        apply_slice(build.denoiser_reflection_histories, &mut applied, &mut total);
    }
    if mode >= 3 {
        apply_slice(build.denoiser_gi_histories, &mut applied, &mut total);
    }
    println!("dlss           title RT denoisers: {label} ({applied}/{total} patches applied)");
    tracing::info!(mode, label, applied, total, "dlss: applied title RT denoiser patches");
}

/// Unless `MOTHERCORE_UPSCALER=off` (or `0`): the title's FidelityFX upscaler is answered
/// by DLSS, FSR or FidelityFX Direct (`mothercore_gpu::dlss`, `mothercore_gpu::fsr`): the four
/// FidelityFX imports go to the layer and the title's upscaler pick is
/// detoured to the FidelityFX path. Everything is checked first (the build's
/// hooks, the imports, NGX, AMD's runtime and FidelityFX Direct's on the host device);
/// each one missing is said, and with none the title is left as it is.
fn dlss(hash: &str, image: &mothercore_loader::LoadedImage) -> Result<()> {
    use mothercore_hle::dlss;
    const DLL: &str = "amd_fidelityfx_loader_xbox";
    let mode = mothercore_game::hooks::hooks(hash).and_then(|h| h.upscaler_mode);
    if !dlss::wanted() {
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
        return Ok(());
    }
    let not_used = |why: &str| {
        println!("dlss           not used: {why}");
        dlss::not_used(why);
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
    };
    let Some(mode) = mode else {
        println!("dlss           not used: no hooks for this build (the upscaler's pick)");
        dlss::not_used("no hooks for this build (the upscaler's pick)");
        return Ok(());
    };
    let imports = [
        ("ffxCreateContext", dlss::create_context as *const () as usize),
        ("ffxDestroyContext", dlss::destroy_context as *const () as usize),
        ("ffxDispatch", dlss::dispatch as *const () as usize),
        ("ffxQuery", dlss::query as *const () as usize),
    ];
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| image.bound_import(DLL, symbol).is_none()) {
        not_used(&format!("no import {missing}"));
        return Ok(());
    }
    // Each upscaler readied by itself: one missing leaves the other.
    let mut ready = false;
    let (amd, ditto) = (mothercore_hle::ffx::Library::Amd, mothercore_hle::ffx::Library::Ditto);
    for (upscaler, name, prepared) in [
        (dlss::DLSS, "DLSS", dlss::prepare()),
        (dlss::FSR, "FSR", mothercore_hle::fsr::prepare(amd)),
        (dlss::DITTO, "FidelityFX Direct", mothercore_hle::fsr::prepare(ditto)),
    ] {
        match prepared {
            Ok(line) => {
                println!("dlss           {name}: {line}");
                ready = true;
            }
            Err(why) => {
                println!("dlss           {name} not there: {why}");
                dlss::missing(upscaler, &why);
            }
        }
    }
    if !ready {
        not_used("neither DLSS, FSR nor FidelityFX Direct is there");
        // #4191: frame generation goes by the layer's upscaler, and the menu
        // still takes it; said here, with what an UPDATE package alone lacks.
        println!("dlss           no frame generation in this run either: it goes by the layer's upscaler");
        if let Some(hint) = std::env::current_exe().ok().as_deref().and_then(Path::parent).and_then(runtimes_hint) {
            println!("dlss           {hint}");
        }
        return Ok(());
    }
    // The imports first: only the FidelityFX path calls them, and it is not
    // taken until the pick is detoured. The console's FidelityFX code is
    // never called.
    for (symbol, entry) in imports {
        image.hook_import(DLL, symbol, entry)?;
        tracing::debug!("hook: {symbol} (MOTHERCORE_UPSCALER)");
    }
    if crate::hooks::upscaler_mode(image.base(), &mode) {
        crate::hooks::upscaler_masks(image.base(), &mode);
        println!("dlss           {}", dlss::choice_line());
        // Frame generation goes by the upscaler dispatch's inputs.
        crate::hooks::camera_source(hash, image.base());
        // Each generator's answer: NGX's where DLSS's prepare made it
        // ready, AMD's where its runtime loads (`mothercore_hle::ffx::prepare`).
        for line in mothercore_hle::dlssfg::prepare() {
            println!("dlss           {line}");
        }
    }
    Ok(())
}

/// What to say where neither the `fsr` nor the `dlss` folder is in
/// `exe_dir` (mothercore.exe's): an UPDATE package extracted into a new folder
/// has neither, and then no upscaler or frame generation of the layer's.
fn runtimes_hint(exe_dir: &Path) -> Option<&'static str> {
    (!exe_dir.join("fsr").is_dir() && !exe_dir.join("dlss").is_dir()).then_some(
        "neither an fsr nor a dlss folder is beside mothercore.exe: the FULL package carries both, the UPDATE package neither (it goes over a FULL install)",
    )
}

#[cfg(test)]
mod runtimes_hint_tests {
    /// #4191: the UPDATE package alone has no `fsr` folder.
    #[test]
    fn the_hint_is_given_only_where_both_folders_are_missing() {
        let dir = std::env::temp_dir().join(format!("mothercore-runtimes-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::runtimes_hint(&dir).is_some());
        std::fs::create_dir_all(dir.join("fsr")).unwrap();
        assert!(super::runtimes_hint(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The debugging aids (README): scheduled stack dumps.
#[cfg(feature = "diagnostics")]
fn diagnostics() {
    mothercore_loader::dump_stacks_on_schedule();
    mothercore_hle::modules::audio::timing_probe();
}

/// DLLs the host or our runtime provide are never taken from the title.
fn title_dll(host: &mothercore_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !mothercore_hle::registry().iter().any(|m| m.serves(dll))
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
struct LateDlls {
    host: mothercore_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: mothercore_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, mothercore_loader::LoadedImage)>>,
    lock: LoaderLock,
}

impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, mothercore_loader::BindReport),
    ) -> Result<Option<usize>> {
        use mothercore_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = mothercore_loader::load_title_dll(
                    file,
                    &self.title_dir,
                    &self.cache_dir,
                    &wanted,
                )?;
                let hle = mothercore_hle::HleResolver::new(self.host.clone());
                let old = mothercore_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = mothercore_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                // As at startup: Bink imports of DLLs loaded later too.
                let resolver = mothercore_hle::modules::bink::SkipMovies { inner: &resolver };
                for (name, dll) in &new {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    show(name, dll.bind_imports(&resolver, self.policy)?);
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                // Visible before their `DllMain`s run, which may load more.
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        // Released on every path out of `hold`, including a panicking `f`:
        // otherwise a panic inside a DLL load leaves the count at 1 and the
        // owner at a dead thread, and every later `hold` waits forever.
        struct Release<'a>(&'a LoaderLock);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let mut owner = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
                owner.1 -= 1;
                if owner.1 == 0 {
                    owner.0 = None;
                    self.0.free.notify_one();
                }
            }
        }
        let _release = Release(self);
        f()
    }
}

#[cfg(test)]
mod loader_lock_tests {
    use super::LoaderLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    /// A panicking closure inside `hold` must not leak the lock: later
    /// `hold`s from other threads must still get in (pre-fix they hang,
    /// because the owner stays `Some(dead thread)` and the count at 1).
    #[test]
    fn hold_releases_the_lock_when_the_closure_panics() {
        let lock = Arc::new(LoaderLock::default());
        let panicked = {
            let lock = lock.clone();
            // Keep the panic message out of the test log.
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let result = std::thread::spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lock.hold(|| panic!("dll load failed"))))
            })
            .join()
            .expect("the worker thread itself must not panic");
            std::panic::set_hook(hook);
            result
        };
        assert!(panicked.is_err(), "the panic must propagate out of hold");

        let counter = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let worker = {
            let lock = lock.clone();
            let counter = counter.clone();
            std::thread::spawn(move || {
                lock.hold(|| {
                    counter.fetch_add(1, Ordering::SeqCst);
                });
                let _ = tx.send(());
            })
        };
        // Fail rather than hang if the lock leaked.
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "hold() deadlocked after a panicking load"
        );
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        let _ = worker.join();
    }
}

/// What `MOTHERCORE_PROMPTS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptsAsked {
    /// `auto`, and unset, empty or unknown: chosen at start.
    Auto,
    /// `xbox`: the title's own prompts.
    Xbox,
    /// `playstation` (`ps`, `dualsense`) or `keys` (`keycaps`, `keyboard`, `kb`).
    Forced(mothercore_game::prompts::Style),
}

/// `MOTHERCORE_PROMPTS`, as [`mothercore_core::switch::word`] reads it.
fn prompts_asked(value: Option<&std::ffi::OsStr>) -> PromptsAsked {
    use mothercore_game::prompts::Style;
    let words = [
        "auto",
        "playstation",
        "ps",
        "dualsense",
        "nintendo",
        "switch",
        "switch-pro",
        "keys",
        "keycaps",
        "keyboard",
        "kb",
        "xbox",
    ];
    match mothercore_core::switch::word_in("MOTHERCORE_PROMPTS", value, &words) {
        Some("xbox") => PromptsAsked::Xbox,
        Some("playstation" | "ps" | "dualsense") => PromptsAsked::Forced(Style::PlayStation),
        Some("nintendo" | "switch" | "switch-pro") => PromptsAsked::Forced(Style::Nintendo),
        Some("keys" | "keycaps" | "keyboard" | "kb") => PromptsAsked::Forced(Style::KeyCaps),
        _ => PromptsAsked::Auto,
    }
}

/// The prompt style `MOTHERCORE_PROMPTS=auto` picks, once at start: key caps when
/// mouse & keyboard is asked for (`MOTHERCORE_CONTROLS=mnk`) or no controller is
/// connected, PlayStation symbols for a DualSense/DS4, else the stock Xbox
/// prompts (`None`).
fn auto_prompt_style() -> Option<mothercore_game::prompts::Style> {
    use mothercore_hle::modules::gameinput::{self, mouse::ControlsMode};
    let mode = gameinput::mouse::controls_mode();
    let style = pick_prompt_style(
        mode,
        gameinput::playstation_pad_present,
        gameinput::xinput_pad_present,
    );
    tracing::info!(
        controls = match mode {
            ControlsMode::Mnk => "mnk",
            ControlsMode::Pad => "pad",
            ControlsMode::Auto => "auto",
        },
        style = match style {
            Some(mothercore_game::prompts::Style::KeyCaps) => "key caps",
            Some(mothercore_game::prompts::Style::PlayStation) => "PlayStation",
            Some(mothercore_game::prompts::Style::Nintendo) => "Nintendo",
            None => "Xbox",
        },
        "prompts: MOTHERCORE_PROMPTS=auto picked the button style"
    );
    style
}

/// What `MOTHERCORE_PROMPTS=auto` shows for the last device used. SDL Switch
/// Pro and paired Joy-Con input selects Nintendo labels. Generic pads
/// retain the existing PlayStation startup fallback; until any input,
/// `at_start` is used.
fn follow_last_input(
    last: Option<mothercore_hle::modules::gameinput::LastInput>,
    at_start: Option<mothercore_game::prompts::Style>,
) -> Option<mothercore_game::prompts::Style> {
    use mothercore_game::prompts::Style;
    use mothercore_hle::modules::gameinput::LastInput;
    match last {
        None => at_start,
        Some(LastInput::KeyboardMouse) => Some(Style::KeyCaps),
        Some(LastInput::PlayStationPad) => Some(Style::PlayStation),
        Some(LastInput::NintendoPad) => Some(Style::Nintendo),
        Some(LastInput::Pad) => (at_start == Some(Style::PlayStation)).then_some(Style::PlayStation),
    }
}

/// [`auto_prompt_style`]'s choice; the pad checks are asked only when needed
/// (an empty XInput slot is slow to answer).
fn pick_prompt_style(
    mode: mothercore_hle::modules::gameinput::mouse::ControlsMode,
    playstation_pad: impl FnOnce() -> bool,
    xinput_pad: impl FnOnce() -> bool,
) -> Option<mothercore_game::prompts::Style> {
    use mothercore_game::prompts::Style;
    use mothercore_hle::modules::gameinput::mouse::ControlsMode;
    if mode == ControlsMode::Mnk {
        Some(Style::KeyCaps)
    } else if playstation_pad() {
        Some(Style::PlayStation)
    } else if mode == ControlsMode::Pad || xinput_pad() {
        None
    } else {
        Some(Style::KeyCaps)
    }
}

#[cfg(test)]
mod prompt_style_tests {
    use super::{PromptsAsked, follow_last_input, pick_prompt_style, prompts_asked};
    use mothercore_hle::modules::gameinput::LastInput;
    use mothercore_game::prompts::Style;
    use mothercore_hle::modules::gameinput::mouse::ControlsMode;
    use std::ffi::OsStr;

    #[test]
    fn prompts_variable_maps_each_word_to_its_style() {
        let asked = |v: &str| prompts_asked(Some(OsStr::new(v)));
        assert_eq!(prompts_asked(None), PromptsAsked::Auto, "unset");
        assert_eq!(asked("auto"), PromptsAsked::Auto);
        assert_eq!(asked("xbox"), PromptsAsked::Xbox);
        for v in ["playstation", "ps", "dualsense", " PS "] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::PlayStation), "{v:?}");
        }
        for v in ["nintendo", "switch", "switch-pro", " Nintendo "] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::Nintendo), "{v:?}");
        }
        for v in ["keys", "keycaps", "keyboard", "kb", "Keys\r"] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::KeyCaps), "{v:?}");
        }
    }

    #[test]
    fn prompts_variable_reads_empty_and_unknown_as_auto() {
        for v in ["", "key", "playstation5", "1"] {
            let asked = prompts_asked(Some(OsStr::new(v)));
            assert_eq!(asked, PromptsAsked::Auto, "{v:?}");
        }
    }

    #[test]
    fn mouse_and_keyboard_asked_for_shows_key_caps_even_with_pads() {
        assert_eq!(pick_prompt_style(ControlsMode::Mnk, || true, || true), Some(Style::KeyCaps));
    }

    #[test]
    fn playstation_pad_shows_playstation_symbols() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || true, || false), Some(Style::PlayStation));
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || true, || false), Some(Style::PlayStation));
    }

    #[test]
    fn xbox_pad_or_pad_mode_keeps_xbox_prompts() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || true), None);
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || false, || false), None);
    }

    #[test]
    fn auto_prompts_follow_the_last_device_used() {
        for at_start in [None, Some(Style::KeyCaps), Some(Style::PlayStation), Some(Style::Nintendo)] {
            assert_eq!(follow_last_input(None, at_start), at_start, "nothing used yet");
            assert_eq!(
                follow_last_input(Some(LastInput::KeyboardMouse), at_start),
                Some(Style::KeyCaps),
                "{at_start:?}"
            );
            assert_eq!(
                follow_last_input(Some(LastInput::PlayStationPad), at_start),
                Some(Style::PlayStation),
                "{at_start:?}"
            );
        }
        for previous in [None, Some(Style::KeyCaps), Some(Style::PlayStation), Some(Style::Nintendo)] {
            assert_eq!(follow_last_input(Some(LastInput::NintendoPad), previous), Some(Style::Nintendo));
            assert_eq!(
                follow_last_input(Some(LastInput::Pad), previous),
                (previous == Some(Style::PlayStation)).then_some(Style::PlayStation),
            );
        }
        assert_eq!(follow_last_input(Some(LastInput::Pad), Some(Style::Nintendo)), None);
    }

    #[test]
    fn no_controller_shows_key_caps() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || false), Some(Style::KeyCaps));
    }

    #[test]
    fn mnk_never_asks_about_pads() {
        let style = pick_prompt_style(
            ControlsMode::Mnk,
            || panic!("PlayStation check asked"),
            || panic!("XInput check asked"),
        );
        assert_eq!(style, Some(Style::KeyCaps));
    }
}

/// The window mode a `MOTHERCORE_BORDERLESS` value (`0`, `1`, `off`, `on`) stands for.
fn borderless_as_mode(value: &str) -> Option<&'static str> {
    match value {
        "1" | "on" => Some("borderless"),
        "0" | "off" => Some("windowed"),
        _ => None,
    }
}

/// The start options chosen in the settings menu (its own file beside the
/// title's settings file, `mothercore_hle::settings`): each variable the
/// environment does not set (or sets blank) is set from it, each budget the command line
/// does not give is taken from it. Run before the advisor, mods and title.
pub fn menu_choices(exe: &Path, stream: Option<u64>, card: Option<u64>) -> (Option<u64>, Option<u64>) {
    let Ok(cfg) = mothercore_core::Config::load() else { return (stream, card) };
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    let manifest = std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = mothercore_hle::runtime::Title::from_manifest(&manifest);
    let Ok(storage) = cfg.data_subdir(&format!("{:08X}/storage", title.id)) else { return (stream, card) };
    let settings = storage.with_file_name("settings.ini");
    mothercore_hle::settings::merge_switches_of(&settings);
    // `MOTHERCORE_BORDERLESS`, the variable of the window switch `display_mode` took in: it fixes the
    // mode as `MOTHERCORE_DISPLAY_MODE` does, which goes first.
    let given = |var: &str| std::env::var(var).ok().map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    if given("MOTHERCORE_DISPLAY_MODE").is_none()
        && let Some(mode) = given("MOTHERCORE_BORDERLESS").as_deref().and_then(borderless_as_mode)
    {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var("MOTHERCORE_DISPLAY_MODE", mode) };
    }
    let value = |key: &str| mothercore_hle::settings::menu_value(&settings, key);
    let vars: [(&str, &'static str, fn(&str) -> Option<&'static str>); 18] = [
        ("controls", "MOTHERCORE_CONTROLS", |v| match v {
            "mnk" => Some("mnk"),
            "pad" => Some("pad"),
            _ => None,
        }),
        ("prompts", "MOTHERCORE_PROMPTS", |v| match v {
            "xbox" => Some("xbox"),
            "auto" => Some("auto"),
            "playstation" => Some("playstation"),
            "nintendo" => Some("nintendo"),
            "keys" => Some("keys"),
            _ => None,
        }),
        ("ds_triggers", "MOTHERCORE_DS_TRIGGERS", |v| match v {
            "0" => Some("0"),
            "1" => Some("1"),
            _ => None,
        }),
        ("ds_trigger_strength", "MOTHERCORE_DS_TRIGGER_STRENGTH", |v| match v {
            "medium" => Some("medium"),
            "weak" => Some("weak"),
            "off" => Some("off"),
            _ => None,
        }),
        ("ds_lightbar", "MOTHERCORE_DS_LIGHTBAR", |v| match v {
            "off" => Some("off"),
            "blue" => Some("blue"),
            "red" => Some("red"),
            "amber" => Some("amber"),
            "magenta" => Some("magenta"),
            "white" => Some("white"),
            _ => None,
        }),
        ("ds_haptics", "MOTHERCORE_DS_HAPTICS", |v| match v {
            "0" => Some("0"),
            "1" => Some("1"),
            _ => None,
        }),
        ("haptics_gain", "MOTHERCORE_HAPTICS_GAIN_DB", |v| match v {
            "0" => Some("0"),
            "4" => Some("4"),
            "6" => Some("6"),
            "8" => Some("8"),
            "10" => Some("10"),
            "12" => Some("12"),
            "14" => Some("14"),
            _ => None,
        }),
        ("mfg_unlocker", "MOTHERCORE_MFG_UNLOCKER", |v| (v == "1").then_some("1")),
        ("fg_backend", "MOTHERCORE_FG_BACKEND", |v| (v == "streamline").then_some("streamline")),
        ("perf_overlay", "MOTHERCORE_PERF_OVERLAY", |v| match v {
            "mini" => Some("mini"),
            "1" | "medium" => Some("medium"),
            _ => None,
        }),
        ("advisor", "MOTHERCORE_NO_ADVISOR", |v| (v == "0").then_some("1")),
        ("stretch", "MOTHERCORE_STRETCH", |v| (v == "1").then_some("1")),
        ("display_mode", "MOTHERCORE_DISPLAY_MODE", |v| (v == "borderless").then_some("borderless")),
        ("panel_corner", "MOTHERCORE_PANEL_CORNER", |v| match v {
            "top-right" => Some("top-right"),
            "bottom-left" => Some("bottom-left"),
            "bottom-right" => Some("bottom-right"),
            _ => None,
        }),
        ("panel_opacity", "MOTHERCORE_PANEL_OPACITY", |v| match v {
            "0" => Some("0"),
            "25" => Some("25"),
            "75" => Some("75"),
            "100" => Some("100"),
            _ => None,
        }),
        ("panel_small_detail", "MOTHERCORE_PANEL_SMALL_DETAIL", |v| (v == "0").then_some("0")),
        ("panel_scale", "MOTHERCORE_PANEL_SCALE", |v| match v {
            "50" => Some("50"),
            "60" => Some("60"),
            "70" => Some("70"),
            "80" => Some("80"),
            "90" => Some("90"),
            "110" => Some("110"),
            "120" => Some("120"),
            "130" => Some("130"),
            "140" => Some("140"),
            "150" => Some("150"),
            _ => None,
        }),
        ("panel_color", "MOTHERCORE_PANEL_COLOR", |v| match v {
            "plum" => Some("plum"),
            "graphite" => Some("graphite"),
            "navy" => Some("navy"),
            "petrol" => Some("petrol"),
            "forest" => Some("forest"),
            "wine" => Some("wine"),
            "violet" => Some("violet"),
            "brown" => Some("brown"),
            "midnight" => Some("midnight"),
            _ => None,
        }),
    ];
    for (key, var, to) in vars {
        if mothercore_hle::settings::env_chooses(std::env::var_os(var).as_deref()) {
            continue;
        }
        if let Some(to) = value(key).as_deref().and_then(to) {
            // SAFETY: at the start, before any thread of ours reads the environment.
            unsafe { std::env::set_var(var, to) };
            mothercore_hle::settings::set_by_menu(var);
            println!("settings       menu: {var}={to}");
        }
    }
    let budget = |key: &str| value(key).and_then(|v| crate::parse_budget_mb(&v).ok());
    (stream.or_else(|| budget("stream_budget")), card.or_else(|| budget("card_budget")))
}
/// `MOTHERCORE_TITLE_WATCHDOG=0`: the title's watchdog is told to quit. It ends
/// the process when its heartbeat has not changed for 30 one-second ticks,
/// by writing to address 0 (`+0x23cf683`, which reads as a crash); mothercore
/// feeds the heartbeat while a draw waits for its pipeline, but a stall
/// elsewhere (stream-in, a long driver call) still trips it. In
/// Mothercore every run on an RTX 5060 Laptop that ended at
/// `+0x23cf683` had stood 30 s with its frames stopped first. The flag is
/// set again every half second, as the title may clear it while it starts.
/// Off by default: with it a real hang stays a hang instead of ending.
struct QuietTitleWatchdog {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for QuietTitleWatchdog {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(worker) = self.worker.take() {
            // Wake the worker immediately; joining guarantees it can no longer
            // touch the mapped image when run returns and drops it.
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn quiet_title_watchdog(base: usize, hash: &blake3::Hash) -> Option<QuietTitleWatchdog> {
    if !std::env::var("MOTHERCORE_TITLE_WATCHDOG").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    let Some(flag) = mothercore_loader::watchdog_quit_flag(base, hash) else {
        eprintln!(
            "MOTHERCORE_TITLE_WATCHDOG=0: the title's watchdog is not where it is in supported build; left alone"
        );
        return None;
    };
    eprintln!("MOTHERCORE_TITLE_WATCHDOG=0: the title's 30 s watchdog is told to quit");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_stop = std::sync::Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name("mothercore-watchdog-off".to_owned())
        .spawn(move || {
            // SAFETY: the guard joins this worker before the mapped image is
            // dropped, so this writable byte remains valid for the worker's life.
            let byte = unsafe { &*(flag as *const std::sync::atomic::AtomicU8) };
            while !worker_stop.load(std::sync::atomic::Ordering::Acquire) {
                byte.fetch_or(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::park_timeout(std::time::Duration::from_millis(500));
            }
        });
    match worker {
        Ok(worker) => Some(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        }),
        Err(error) => {
            eprintln!(
                "MOTHERCORE_TITLE_WATCHDOG=0: the title's watchdog could not be told to quit: {error}"
            );
            None
        }
    }
}

#[cfg(test)]
mod quiet_title_watchdog_tests {
    use super::QuietTitleWatchdog;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn dropping_the_guard_stops_and_joins_its_worker() {
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker_finished = Arc::clone(&finished);
        let worker = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::park();
            }
            worker_finished.store(true, Ordering::Release);
        });

        drop(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        });
        assert!(finished.load(Ordering::Acquire));
    }
}

#[cfg(test)]
mod crash_log_tests {
    use super::{arms_dred, new_entry};

    fn new_gpu_failure<'a>(text: &'a str, armed: &str, now: u64) -> Option<&'a str> {
        new_entry(text, "host GPU failure", armed, now)
    }

    const GPU: &str = "unix time 1796682035, process 12996\nmothercore: host GPU failure: host GPU device removed after 12 submissions\n\n";
    const TITLE: &str = "unix time 1796690291, process 14644\nmothercore: unhandled exception 0x80000003 at mothercore-image.dll+0x1330a44\n  rax 0x0\n";

    #[test]
    fn only_a_recent_gpu_failure_as_the_last_entry_counts() {
        let now = 1796682035 + 3600;
        assert_eq!(new_gpu_failure(GPU, "", now), Some("unix time 1796682035, process 12996"));
        // An exception of the title after it: the last entry is not a GPU failure.
        assert_eq!(new_gpu_failure(&format!("{GPU}{TITLE}"), "", 1796690291 + 60), None);
        // Older than three days.
        assert_eq!(new_gpu_failure(GPU, "", 1796682035 + 4 * 24 * 3600), None);
        assert_eq!(new_gpu_failure("", "", now), None);
        assert_eq!(new_gpu_failure("unix time x, process 1\nmothercore: host GPU failure\n", "", now), None);
    }

    #[test]
    fn a_gpu_failure_counts_once() {
        let now = 1796682035 + 3600;
        let armed = new_gpu_failure(GPU, "", now).expect("a new failure");
        assert_eq!(new_gpu_failure(GPU, armed, now), None);
        assert_eq!(new_gpu_failure(GPU, &format!("{armed}\r\n"), now), None);
        // The next failure counts again, in the same second too.
        let again = GPU.replace("12996", "13000");
        assert_eq!(new_gpu_failure(&format!("{GPU}{again}"), armed, now), Some("unix time 1796682035, process 13000"));
    }

    const STALL: &str = "unix time 1796682005, process 12996\nmothercore: GPU stall open: no frame begun for 3 s (frame 22701); GPU work in flight: 1 submissions, 24 lists\n  submission 9 (graphics queue): pipelines {}\n\n";
    const ENDED: &str = "unix time 1796682009, process 12996\nmothercore: GPU stall ended after 7120 ms\n\n";
    const NOW: u64 = 1796682035 + 3600;

    #[test]
    fn an_open_stall_arms_one_run_without_a_crash_entry() {
        // No `crashes.log` at all, as after a hang Windows never reset.
        let (why, armed) = arms_dred("", STALL, "", NOW).expect("an open stall");
        assert_eq!(why, "stopped with work on the GPU");
        assert_eq!(armed, "unix time 1796682005, process 12996\n");
        assert_eq!(arms_dred("", STALL, &armed, NOW), None);
        // An exception of the title's in `crashes.log` does not hide it.
        assert!(arms_dred(TITLE, STALL, "", 1796690291 + 60).is_some());
        // The armed run stalls again and leaves no removal: one more run.
        let again = STALL.replace("12996", "13000");
        assert!(arms_dred("", &format!("{STALL}{again}"), &armed, NOW).is_some());
    }

    #[test]
    fn a_stall_the_run_got_over_arms_nothing() {
        assert_eq!(arms_dred("", &format!("{STALL}{ENDED}"), "", NOW), None);
        assert_eq!(arms_dred("", STALL, "", 1796682005 + 4 * 24 * 3600), None);
        assert_eq!(arms_dred("", "", "", NOW), None);
    }

    #[test]
    fn a_stall_and_the_failure_it_ended_in_arm_once() {
        let (why, armed) = arms_dred(GPU, STALL, "", NOW).expect("a new failure");
        assert_eq!(why, "ended in a host GPU failure");
        assert_eq!(arms_dred(GPU, STALL, &armed, NOW), None);
        // A file kept by an earlier version holds the failure's line alone.
        assert!(arms_dred(GPU, "", "unix time 1796682035, process 12996", NOW).is_none());
    }
}

/// The title's `clzero` zeroing loops done by stores of ours where the
/// processor has no `clzero` and `MOTHERCORE_ZERO_LOOPS` asks
/// (`mothercore_loader::zeroloops`): one exception a loop otherwise.
fn zero_loops(image: &mothercore_loader::LoadedImage) {
    if !mothercore_loader::zeroloops::wanted() {
        return;
    }
    const EXECUTE: u32 = 0x2000_0000;
    let base = image.base();
    let info = image.info();
    let ranges: Vec<(usize, usize)> = info
        .sections
        .iter()
        .filter(|s| s.characteristics & EXECUTE != 0)
        .map(|s| (base + s.rva as usize, s.virtual_size as usize))
        .collect();
    // SAFETY: the image's executable sections, mapped at `base`; no title
    // code runs yet.
    match unsafe { mothercore_loader::zeroloops::patch(base, info.size_of_image as usize, &ranges) } {
        Ok((patched, refused)) => tracing::info!(
            patched,
            refused,
            "console instructions: the title's clzero loops done by stores of ours (MOTHERCORE_ZERO_LOOPS)"
        ),
        Err(e) => tracing::warn!("console instructions: clzero loops not patched: {e}"),
    }
}
