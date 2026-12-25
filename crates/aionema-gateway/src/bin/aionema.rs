//! Local Aionema host and operator credential management.
use aionema_gateway::{
    HostError,
    config::Settings,
    initialize, launch,
    web::{App, router},
};
use std::{io::Write, net::SocketAddr};

const HELP: &str = "Usage: aionema serve | launch | health | gpu-probe [BACKEND] | mps-bridge SERVER_DIRECTORY (macOS) | --version | verify-catalog DIRECTORY [PREVIOUS_INDEX] | admin add NAME | admin reset-password NAME | admin revoke NAME | erase-event ROOM_ID EVENT_ID LIFE_ID\nAIONEMA_DATA selects the data directory. AIONEMA_LISTEN defaults to 127.0.0.1:8787.\nOn first launch, set AIONEMA_LIFE_NAME or sign in as the deployer to choose a name.";
async fn stopping() {
    #[cfg(unix)]
    {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _=tokio::signal::ctrl_c()=>(),_=term.recv()=>() };
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(),[s] if s=="--help"||s=="-h") {
        println!("{HELP}");
        return Ok(());
    }
    if matches!(args.as_slice(),[s] if s=="--version"||s=="-V") {
        println!(
            "Aionema {} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("AIONEMA_REVISION")
        );
        return Ok(());
    }
    if let [op, dir, previous @ ..] = args.as_slice() {
        if op == "verify-catalog" && previous.len() <= 1 {
            let count = aionema_gateway::web::verify_plugin_catalog(
                std::path::Path::new(dir),
                previous.first().map(std::path::Path::new),
            )?;
            println!("Verified {count} native plugin releases");
            return Ok(());
        }
    }
    if let [op, backend @ ..] = args.as_slice() {
        if op == "gpu-probe" && backend.len() <= 1 {
            use aionema_life::compute::{self, GpuBackend};
            let setting = backend
                .first()
                .cloned()
                .or_else(|| std::env::var("AIONEMA_GPU").ok())
                .unwrap_or("auto".into());
            let requested = GpuBackend::from_setting(&setting)
                .ok_or("choose auto, opencl, cuda, rocm, oneapi or mps")?;
            let (api, device) = compute::probe_for(requested).map_err(|why| why.code())?;
            let (output, report) = compute::with_backend(true, api, || {
                compute::linear(
                    &[1., 2., -1., -2., 0., 3.],
                    &[1., 3., -2., 2., -1., 1., -3., 0., 1.],
                    3,
                    3,
                )
            });
            if output.as_deref() != Some(&[9., -1., -4., -8., -1., 9.][..])
                || report.gpu_ops != 1
                || report.backend != Some(api)
            {
                return Err("GPU projection failed verification".into());
            }
            println!(
                "{}",
                serde_json::json!({"backend":api,"device":device,"gpu_ops":report.gpu_ops})
            );
            return Ok(());
        }
        #[cfg(all(feature = "ethos5m", target_os = "macos"))]
        if op == "mps-bridge" && backend.len() == 1 {
            aionema_life::compute::serve_mps(std::path::Path::new(&backend[0]))?;
            return Ok(());
        }
    }
    let launcher = matches!(args.as_slice(),[s] if s=="launch");
    let bind: SocketAddr = std::env::var("AIONEMA_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8787".into())
        .parse()?;
    if matches!(args.as_slice(),[s] if s=="health") {
        return if launch::healthy(bind) {
            println!("Aionema is ready");
            Ok(())
        } else {
            Err("Aionema is not ready".into())
        };
    }
    if launcher && bind.port() != 0 && launch::healthy(bind) {
        if !launch::serving_data(bind, &launch::data_path(true)) {
            return Err("this port already serves another or unverified Aionema directory; choose another AIONEMA_LISTEN address".into());
        }
        println!("Aionema console: http://{}", launch::local(bind));
        launch::open_browser(bind);
        return Ok(());
    }
    let local_data = launch::data_path(false);
    let packaged_admin = args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "admin" | "erase-event"))
        && !Settings::path(&local_data).is_file();
    let data = launch::data_path(launcher || packaged_admin);
    match args.as_slice() {
        [] | [_] if args.is_empty() || args[0] == "serve" || launcher => {
            let supplied = std::env::var("AIONEMA_ADMIN_TOKEN").ok();
            if let Some(token) = initialize(&data, supplied.as_deref())? {
                println!("First administrator token (shown once): {token}");
            }
            let app = App::new(data.clone(), std::env::var("AIONEMA_GATEWAY_TOKEN").ok())?;
            let listener = tokio::net::TcpListener::bind(bind).await?;
            let _connections = app.start_connections()?;
            app.resume_learning()?;
            let rebuild = app.start_visual_rebuild_worker();
            let initiatives = app.start_initiative_worker();
            println!(
                "Aionema console: http://{}",
                launch::local(listener.local_addr()?)
            );
            std::io::stdout().flush()?;
            if launcher {
                launch::open_browser(listener.local_addr()?);
            }
            let (every, _) = app.maintenance_interval()?;
            let worker = if every > 0 {
                let host = app.clone();
                Some(tokio::spawn(async move {
                    let mut first = 0_usize;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(every)).await;
                        if host.setup_required() {
                            continue;
                        }
                        let worker = host.clone();
                        let result =
                            tokio::task::spawn_blocking(move || worker.maintenance_wake(first))
                                .await;
                        if !matches!(
                            result,
                            Ok(Ok(()))
                                | Ok(Err(HostError::Store(
                                    aionema_runtime::store::StoreError::Budget(_)
                                )))
                        ) {
                            eprintln!("A local maintenance wake could not complete.");
                        }
                        first = first.wrapping_add(1);
                    }
                }))
            } else {
                None
            };
            axum::serve(listener, router(app))
                .with_graceful_shutdown(stopping())
                .await?;
            if let Some(rebuild) = rebuild {
                rebuild.abort();
                let _ = rebuild.await;
            }
            if let Some(initiatives) = initiatives {
                initiatives.abort();
                let _ = initiatives.await;
            }
            if let Some(worker) = worker {
                worker.abort();
                let _ = worker.await;
            }
        }
        [cmd, room, event, life] if cmd == "erase-event" => {
            let mut db = aionema_runtime::store::Ledger::open(aionema_gateway::life_path(&data))?;
            let scope = aionema_gateway::resolve(&db, room)?;
            let life = serde_json::from_value(serde_json::Value::String(life.clone()))
                .map_err(|_| HostError::Bad("expected the exact LifeId"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&db.erase_evidence(
                    life,
                    &scope,
                    event,
                    &aionema_gateway::WallClock
                )?)?
            );
        }
        [cmd, op, name] if cmd == "admin" && Settings::path(&data).is_file() => {
            let mut settings = Settings::open(&Settings::path(&data))?;
            match op.as_str() {
                "add" => println!(
                    "Administrator token for {name} (shown once): {}",
                    settings.add_admin(name)?
                ),
                "reset-password" => println!(
                    "One-use sign-in token for {name} (shown once): {}",
                    settings.reset_password(name)?
                ),
                "revoke" => {
                    let mut ledger =
                        aionema_runtime::store::Ledger::open(aionema_gateway::life_path(&data))?;
                    if !settings.revoke_admin(name, &mut ledger)? {
                        return Err(
                            HostError::Bad("unknown administrator or protected deployer").into(),
                        );
                    }
                }
                _ => return Err(HELP.into()),
            }
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}
