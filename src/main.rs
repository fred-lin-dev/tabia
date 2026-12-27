mod api;
mod chess;
mod pgn;
mod store;

use std::{
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};

const HELP: &str = "tabia : répertoire d'ouvertures et répétition espacée

  --host ADRESSE   adresse d'écoute (défaut : 127.0.0.1)
  --port PORT      port (défaut : 8787)
  --data DOSSIER   dossier des données (défaut : ~/.local/share/tabia)";

struct Args {
    host: IpAddr,
    port: u16,
    data: PathBuf,
}

fn args() -> Result<Args> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".local/share")))
        .context("dossier personnel introuvable, utilise --data")?
        .join("tabia");
    let mut a = Args { host: Ipv4Addr::LOCALHOST.into(), port: 8787, data };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().with_context(|| format!("il manque une valeur à {arg}"));
        match arg.as_str() {
            "--host" => a.host = value()?.parse().context("--host")?,
            "--port" => a.port = value()?.parse().context("--port")?,
            "--data" => a.data = value()?.into(),
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            _ => bail!("option inconnue : {arg}\n\n{HELP}"),
        }
    }
    Ok(a)
}

#[tokio::main]
async fn main() -> Result<()> {
    let a = args()?;
    std::fs::create_dir_all(&a.data)?;
    let store = Arc::new(Mutex::new(store::Store::open(&a.data.join("tabia.db"))?));

    let (for_backup, dir) = (store.clone(), a.data.join("sauvegardes"));
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            let s = for_backup.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = s.backup(&dir, 14) {
                eprintln!("sauvegarde impossible : {e:#}");
            }
        }
    });

    let listener = tokio::net::TcpListener::bind((a.host, a.port))
        .await
        .with_context(|| format!("impossible d'écouter sur {}:{}", a.host, a.port))?;
    println!("Tabia : http://{}", listener.local_addr()?);
    println!("Données : {}", a.data.display());
    if !a.host.is_loopback() {
        println!("Attention : pas de mot de passe, tout ton réseau local peut y accéder.");
    }
    axum::serve(listener, api::router(store))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
