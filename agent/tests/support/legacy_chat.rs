//! Pre-contract recordings contain obsolete wire names. Replay those scripts
//! through the saved-session compatibility route, never a production mode flag.
use super::*;
pub(super) trait LegacyChat {
    fn command(&mut self) -> &mut std::process::Command;
    fn with_legacy_session(&mut self) -> &mut Self {
        let cmd = self.command();
        let args = cmd
            .get_args()
            .map(|v| v.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        if args.iter().any(|v| v == "chat") && !args.iter().any(|v| v == "--session") {
            let flag = |name: &str| {
                args.windows(2)
                    .find(|p| p[0] == name)
                    .map(|p| p[1].as_str())
            };
            let root = Path::new(flag("--vault").unwrap());
            let cfg = flag("--config")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| root.join(".pm-agent/config.toml"));
            let session = Session::new(
                &Config::read(&cfg).unwrap(),
                flag("--stage").unwrap_or("workflow"),
            )
            .unwrap();
            store::Store::open(&root.join(".pm-agent/runtime.sqlite3"))
                .unwrap()
                .save(&session.id, &session)
                .unwrap();
            cmd.args(["--session", &session.id]);
        }
        self
    }
}
impl LegacyChat for std::process::Command {
    fn command(&mut self) -> &mut std::process::Command {
        self
    }
}
impl LegacyChat for tokio::process::Command {
    fn command(&mut self) -> &mut std::process::Command {
        self.as_std_mut()
    }
}
