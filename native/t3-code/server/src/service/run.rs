use super::*;
use std::process::{Command, Stdio};

fn path(home: &Path) -> Result<std::ffi::OsString> {
    let mut paths = vec![
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        home.join(".bun/bin"),
    ];
    #[cfg(unix)]
    paths.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ]
        .map(PathBuf::from),
    );
    if let Some(search) = env::var_os("PATH") {
        for item in env::split_paths(&search) {
            if item.is_absolute() && !paths.contains(&item) {
                paths.push(item);
            }
        }
    }
    Ok(env::join_paths(paths)?)
}

/// The OS starts this entry point, so service.env can be read at each boot
/// without interpolating any data into a shell script or system unit.
pub fn launch(profile: &Path) -> Result<()> {
    super::check_routes(profile, &json!({}))?;
    crate::server::prepare(profile)?;
    let current = Installation::read(Plan::current(profile)?)?;
    let plan = current.old.context("This service has been uninstalled")?;
    ensure!(
        plan.profile == current.plan.profile
            && plan.home == current.plan.home
            && plan.cli == current.plan.cli,
        "Service is managed by another installation"
    );
    let config = current.settings;
    let project = if let Some(folder) = config.entries.get("T3CODE_SERVICE_PROJECT") {
        let dir = Path::new(&folder);
        ensure!(
            dir.is_absolute() && dir.is_dir(),
            "Service project unavailable"
        );
        dir.to_owned()
    } else {
        // A fresh background service must not turn a desktop-only folder
        // grant into network access merely because that folder was last open.
        let dir = plan.profile.join("projects/Workspace");
        ensure!(!dir.is_symlink(), "Unexpected workspace link");
        fs::create_dir_all(&dir)?;
        dir
    };
    let mut command = Command::new(plan.server());
    command
        .arg("--service")
        .arg("--base-dir")
        .arg(&plan.profile)
        .arg("--port")
        .arg(config.port()?.to_string());
    if let Some(host) = config.lan()? {
        command.arg("--host").arg(host.to_string());
    }
    command
        .arg(project)
        .current_dir(&plan.home)
        .stdin(Stdio::null())
        .env("PATH", path(&plan.home)?)
        .envs(&config.entries)
        .env("T3CODE_BASE_DIR", &plan.profile);
    let log = plan.log();
    ensure!(!log.is_symlink(), "Unexpected service log link");
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let output = options.open(log)?;
    command.stdout(output.try_clone()?).stderr(output);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().into())
    }
    #[cfg(not(unix))]
    {
        let status = command.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
