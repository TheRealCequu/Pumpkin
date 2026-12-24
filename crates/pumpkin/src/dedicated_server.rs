use std::{
    fmt::Display,
    net::SocketAddr,
    process::exit,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use pumpkin::{
    DedicatedServerOptions,
    benchmark::RunFolder,
    takeover::{self, Report},
};
use pumpkin_config::{LoadConfiguration, PumpkinConfig};
use pumpkin_core::{
    PumpkinServer, SERVER_EXIT_CODE, console_output, data::VanillaData,
    plugin::loader::PluginLoader,
};
#[cfg(feature = "java-plugins")]
use pumpkin_core::{STOP_INTERRUPT, console};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_util::text::{TextComponent, flame::SPARK};
use pumpkin_wasm_host::WasmPluginLoader;
use pumpkin_world::{
    CURRENT_BEDROCK_MC_PROTOCOL, CURRENT_BEDROCK_MC_VERSION,
    world_info::{data_files::holds_a_world, directory_lock::DirectoryLock},
};
use tokio_util::task::TaskTracker;
use tracing::{debug, info, warn};

const CARGO_PKG_VERSION: &str = env!("CARGO_PKG_VERSION");
const ISSUES_URL: &str = "https://github.com/TheRealCequu/PhynixMC/issues";

#[allow(clippy::too_many_lines)]
pub async fn run(options: DedicatedServerOptions) {
    let time = Instant::now();

    let exec_dir = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));

    let takeover =
        takeover::run(&exec_dir, options.take_over).unwrap_or_else(|error| refuse(&error));
    let mut config = PumpkinConfig::load(&exec_dir).unwrap_or_else(|error| refuse(&error));

    if options.init_settings {
        if let Some(report) = takeover {
            show(&report);
        }
        exit(0);
    }
    let settings_file = PumpkinConfig::path_in(&exec_dir);

    let mut start_options = Vec::new();
    if let Some(port) = options.port {
        let networking = &mut config.advanced.networking;
        // Panels publish one port, so a query service that shares it moves along.
        let port_option = if options.host.is_some() {
            "--host and --port"
        } else {
            "--port (only the port)"
        };
        if networking.query.address.port() == networking.java.address.port() {
            networking.query.address.set_port(port);
            start_options.push(("networking.query.address", port_option));
        }
        networking.java.address.set_port(port);
        start_options.push(("networking.java.address", port_option));
    }
    if let Some(host) = options.host {
        let networking = &mut config.advanced.networking;
        networking.java.address.set_ip(host);
        networking.query.address.set_ip(host);
        networking.bedrock.nethernet.address.set_ip(host);
        // The first entry for a setting counts, so these don't replace the ones above.
        for path in [
            "networking.java.address",
            "networking.query.address",
            "networking.bedrock.nethernet.address",
        ] {
            start_options.push((path, "--host (only the IP)"));
        }
    }

    // Converting and upgrading change the world before the server opens and locks it itself. And the
    // logger puts the log of the last start away, which can be that of a server that still runs.
    let world_dir = exec_dir.join(config.basic.get_world_path());
    let world_lock =
        DirectoryLock::create(&world_dir).unwrap_or_else(|error| refuse(&error.to_string()));

    pumpkin_core::init_logger(&config.advanced);

    if let Some(report) = takeover {
        if !report.is_new && !report.taken.is_empty() {
            say(text(
                "Took over the server that ran here before. Its world, lists and server.properties are \
                 unchanged",
            ));
        }
        for line in report.taken {
            info!("Taken over: {line}");
        }
        for line in report.notes {
            warn!("Please note: {line}");
        }
    }
    let vanilla_data = VanillaData::load().unwrap_or_else(|error| fail(error));

    if let Some(target_arg) = options.convert_world {
        let anvil_default = match &config.advanced.world.chunk {
            pumpkin_config::chunk::ChunkConfig::Anvil(cfg) => cfg.clone(),
            _ => pumpkin_config::chunk::AnvilChunkConfig::default(),
        };
        let Some(target_config) =
            pumpkin_world::chunk::io::converter::parse_chunk_config(&target_arg, anvil_default)
        else {
            fail(format!(
                "Unknown chunk format '{target_arg}'. Expected 'pump', 'anvil', or 'linear'."
            ));
        };
        let target_format =
            pumpkin_world::chunk::io::converter::RegionFormat::from_config(&target_config);
        say(text("Converting world at ")
            .add_child(value(world_dir.display()))
            .add_child(text(" to "))
            .add_child(value(target_format.name()))
            .add_child(text(" format...")));
        match pumpkin_world::chunk::io::converter::convert_world(&world_dir, &target_config, true) {
            Ok(stats) => {
                say(text("Converted ")
                    .add_child(value(stats.regions_converted))
                    .add_child(text(" region(s) ("))
                    .add_child(value(stats.chunks_converted))
                    .add_child(text(" chunk(s)) to "))
                    .add_child(value(target_format.name()))
                    .add_child(text(" format in "))
                    .add_child(milliseconds(time.elapsed())));
                exit(0);
            }
            Err(err) => fail(format!("World conversion failed: {err}")),
        }
    }

    say(text("Starting Phynix ")
        .add_child(value(CARGO_PKG_VERSION))
        .add_child(text(" | Java "))
        .add_child(value(CURRENT_MC_VERSION))
        .add_child(text(" (protocol "))
        .add_child(value(CURRENT_MC_VERSION.protocol_version()))
        .add_child(text(") | Bedrock "))
        .add_child(value(CURRENT_BEDROCK_MC_VERSION))
        .add_child(text(" (protocol "))
        .add_child(value(CURRENT_BEDROCK_MC_PROTOCOL))
        .add_child(text(")")));

    debug!(
        "Build info: FAMILY: \"{}\", OS: \"{}\", ARCH: \"{}\", BUILD: \"{}\"",
        std::env::consts::FAMILY,
        std::env::consts::OS,
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "Debug"
        } else {
            "Release"
        }
    );
    if cfg!(debug_assertions) {
        let warning = text(
            "This is an unoptimized debug build. Do not use it for performance testing; run `cargo run --release` or use a release binary.",
        );
        warn!("{}", warning.flame().to_pretty_console());
    }
    say(text("Report issues on ").add_child(value(ISSUES_URL)));

    // The upgrades below would change the chunks before the server finds out.
    if !world_dir.join("level.dat").exists() && holds_a_world(&world_dir) {
        fail(format!(
            "{} has parts of a world, but no level.dat. Put it back from a copy, or move the \
             folder aside to start a new world",
            world_dir.display()
        ));
    }

    if options.force_upgrade {
        let anvil_cfg = match &config.advanced.world.chunk {
            pumpkin_config::chunk::ChunkConfig::Anvil(cfg) => cfg.clone(),
            _ => pumpkin_config::chunk::AnvilChunkConfig::default(),
        };
        let upgrade_dir = world_dir.clone();
        say(text("Forcing world upgrade for ")
            .add_child(value(upgrade_dir.display()))
            .add_child(text("...")));
        let upgrade_started = Instant::now();
        match tokio::task::spawn_blocking(move || {
            pumpkin_world::chunk::io::converter::force_upgrade_world(&upgrade_dir, &anvil_cfg)
        })
        .await
        {
            Ok(Ok(stats)) => {
                say(text("Force-upgraded ")
                    .add_child(value(stats.chunks_converted))
                    .add_child(text(" chunk(s) across "))
                    .add_child(value(stats.regions_converted))
                    .add_child(text(" region(s) in "))
                    .add_child(milliseconds(upgrade_started.elapsed())));
            }
            Ok(Err(err)) => fail(format!("World force-upgrade failed: {err}")),
            Err(err) => fail(format!("World force-upgrade task panicked: {err}")),
        }
    } else {
        match tokio::task::spawn_blocking(move || {
            pumpkin_world::chunk::io::converter::upgrade_pump_world(&world_dir)
        })
        .await
        {
            Ok(Ok(stats)) if stats.chunks_converted > 0 => {
                say(text("Upgraded ")
                    .add_child(value(stats.chunks_converted))
                    .add_child(text(" legacy .pump chunk(s) across "))
                    .add_child(value(stats.regions_converted))
                    .add_child(text(" region(s) to PUMP 1.1")));
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => fail(format!("Failed to upgrade legacy .pump chunks: {err}")),
            Err(err) => fail(format!("Legacy .pump upgrade task panicked: {err}")),
        }
    }

    #[cfg(feature = "java-plugins")]
    let java_plugins = tokio::select! {
        prepared = pumpkin_java::JavaPlugins::prepare(
            &exec_dir,
            &config.advanced.plugins,
            // So that `stop` works already. Not sooner, because other plugins ask questions there.
            || console::open(&config.advanced.commands),
        ) => {
            prepared.unwrap_or_else(|error| fail(without_plugins(&error)))
        }
        () = STOP_INTERRUPT.cancelled() => exit(0),
    };
    drop(world_lock);

    let wasm_loader = Arc::new(WasmPluginLoader::new(
        config.advanced.plugins.verify_signatures,
    ));
    let native_wit_loader = Arc::new(wasm_loader.native_wit_loader());
    let plugin_loaders: Vec<Arc<dyn PluginLoader>> = vec![wasm_loader, native_wit_loader];

    let mut pumpkin_server = PumpkinServer::new(
        config.basic,
        config.advanced,
        config.telemetry,
        vanilla_data,
        plugin_loaders,
        true,
    )
    .await
    .unwrap_or_else(|error| fail(error.to_string()));
    pumpkin_server
        .server
        .use_settings_file(settings_file, start_options);
    #[cfg(feature = "java-plugins")]
    let java_plugins = match java_plugins {
        Some(plugins) => match plugins.boot(&pumpkin_server.server).await {
            Ok(plugins) => {
                if let Err(error) = plugins.ready().await {
                    plugins.stop().await;
                    pumpkin_server.shutdown(&TaskTracker::new()).await;
                    fail(without_plugins(&error))
                }
                Some(plugins)
            }
            Err(error) => {
                pumpkin_server.shutdown(&TaskTracker::new()).await;
                fail(without_plugins(&error))
            }
        },
        None => None,
    };
    if let Err(error) = pumpkin_server.open().await {
        #[cfg(feature = "java-plugins")]
        if let Some(plugins) = java_plugins {
            plugins.stop().await;
        }
        pumpkin_server.shutdown(&TaskTracker::new()).await;
        fail(error.to_string());
    }
    // These may wait for a tick while they load.
    let plugin_wait_time = pumpkin_server.init_plugins().await;
    // Only now, because functions can use the commands of plugins.
    let server = &pumpkin_server.server;
    server.datapack_manager.warn_about_broken_functions(server);

    RunFolder::remove_leftovers(&exec_dir);

    let time_elapsed = time.elapsed().saturating_sub(plugin_wait_time);

    say(text("Started server; took ").add_child(milliseconds(time_elapsed)));
    let networking = &pumpkin_server.server.advanced_config.networking;
    let mut ports = Vec::new();
    if networking.java.enabled {
        ports.push(port("Java Edition: ", networking.java.address));
    }
    if networking.bedrock.enabled {
        ports.push(port(
            "Bedrock Edition: ",
            networking.bedrock.nethernet.address,
        ));
    }
    // Panels search the console for this text, so no colours may cut through it.
    info!(
        "Server is now running. Connect using port: {}",
        ports.join(" | ")
    );
    // Eggs made for `server.jar` wait for this line.
    info!(
        "Done ({:.3}s)! For help, type \"help\"",
        time_elapsed.as_secs_f64()
    );

    pumpkin_server
        .start_with(async || {
            #[cfg(feature = "java-plugins")]
            if let Some(plugins) = java_plugins {
                plugins.stop().await;
            }
        })
        .await;

    console_output::stop_using_printer();
    say(text("The server has stopped."));

    exit(SERVER_EXIT_CODE.load(Ordering::Acquire));
}

/// One of the plugins may be what protects the server.
#[cfg(feature = "java-plugins")]
fn without_plugins(error: &impl Display) -> String {
    let error = format!("{error:#}");
    format!(
        "The server does not start without its Java plugins. {}. To start without them, and without \
         what they protect, set enabled = false under [plugins.java] in phynix.toml",
        error.trim_end_matches('.')
    )
}

fn text(text: &'static str) -> TextComponent {
    TextComponent::text(text)
}

fn value(value: impl Display) -> TextComponent {
    TextComponent::text(value.to_string()).color_rgb(SPARK)
}

fn milliseconds(time: Duration) -> TextComponent {
    value(format!("{}ms", time.as_millis()))
}

fn port(edition: &'static str, address: SocketAddr) -> String {
    text(edition)
        .add_child(value(address))
        .flame()
        .to_pretty_console()
}

fn say(message: TextComponent) {
    info!("{}", message.flame().to_pretty_console());
}

#[expect(clippy::print_stdout, reason = "there is no log without a server")]
fn show(report: &Report) {
    for line in &report.taken {
        println!("Taken over: {line}");
    }
    for line in &report.notes {
        println!("Please note: {line}");
    }
}

#[expect(
    clippy::print_stderr,
    reason = "a server that doesn't start leaves the log alone"
)]
fn refuse(message: &str) -> ! {
    eprintln!("{message}");
    exit(1);
}

fn fail(message: String) -> ! {
    console_output::stop_using_printer();
    if !tracing::enabled!(tracing::Level::ERROR) {
        refuse(&message);
    }
    tracing::error!(
        "{}",
        TextComponent::text(message).embers().to_pretty_console()
    );
    exit(1);
}
