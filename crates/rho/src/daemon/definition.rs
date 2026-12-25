//! The text of the definitions rho writes for a service manager: a systemd
//! user unit, a launchd agent, or a scheduled task. What all of them share
//! is here, above all quoting every value so its manager reads it back as
//! written; what a service asks of its manager comes from its owner.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Context as _;

use super::service::xml_escape;

/// What a service runs, and what its definition says about it.
#[derive(Clone, Debug)]
pub(crate) struct Definition<'a> {
    /// What the file says first, so its owner tells it from one saved by
    /// hand.
    pub(crate) written_by: &'a str,
    /// A second comment, for its owner to read back. An XML comment may
    /// not hold `--`.
    pub(crate) record: Option<String>,
    pub(crate) description: &'a str,
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) environment: Vec<(String, String)>,
}

impl Definition<'_> {
    fn comments(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.written_by).chain(self.record.as_deref())
    }

    /// A systemd user unit with every value quoted, started at login. `unit`
    /// and `service` are whole lines for those sections.
    pub(crate) fn systemd_unit(&self, unit: &str, service: &str) -> anyhow::Result<String> {
        let program = utf8(&self.program)?;
        // systemd refuses these in the executable's path, escaped or not, and
        // expands no variables there (checked against systemd 249).
        if program.contains(['"', '\'', '\\']) {
            anyhow::bail!(
                "systemd cannot run {program}: its path holds a quote or a backslash; install rho elsewhere"
            );
        }
        let exec: Vec<String> = std::iter::once(program.replace('%', "%%"))
            .chain(
                self.args
                    .iter()
                    .map(|arg| systemd_escape(arg, /*expands_variables*/ true)),
            )
            .map(|arg| format!("\"{arg}\""))
            .collect();
        let mut text = String::new();
        for comment in self.comments() {
            let _ = writeln!(text, "# {comment}");
        }
        let _ = write!(
            text,
            "[Unit]\nDescription={}\n{unit}\n[Service]\nExecStart={}\n",
            self.description,
            exec.join(" ")
        );
        for (name, value) in &self.environment {
            let assignment =
                systemd_escape(&format!("{name}={value}"), /*expands_variables*/ false);
            let _ = writeln!(text, "Environment=\"{assignment}\"");
        }
        let _ = write!(text, "{service}\n[Install]\nWantedBy=default.target\n");
        Ok(text)
    }

    /// The launchd agent `label`. `settings` is the XML of its other keys.
    pub(crate) fn launchd_plist(&self, label: &str, settings: &str) -> anyhow::Result<String> {
        let mut plist = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n"
            .to_owned();
        for comment in self.comments() {
            let _ = writeln!(plist, "<!-- {comment} -->");
        }
        let _ = write!(
            plist,
            "<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n",
            xml_escape(label)
        );
        plist.push_str("  <key>ProgramArguments</key>\n  <array>\n");
        for arg in std::iter::once(utf8(&self.program)?).chain(self.args.iter().map(String::as_str))
        {
            let _ = writeln!(plist, "    <string>{}</string>", xml_escape(arg));
        }
        plist.push_str("  </array>\n  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (name, value) in &self.environment {
            let _ = writeln!(
                plist,
                "    <key>{}</key>\n    <string>{}</string>",
                xml_escape(name),
                xml_escape(value)
            );
        }
        let _ = write!(plist, "  </dict>\n{settings}</dict>\n</plist>\n");
        Ok(plist)
    }

    /// A scheduled task that runs this as `user`, a SID: at that user's login
    /// only, which a user may register for themselves without elevation, and
    /// from its registration, as a logon trigger's repetition starts only
    /// once a login fires it; then every minute, which restarts a program
    /// that stopped and, by `IgnoreNew`, starts nothing while one runs. With
    /// their own token at its limited level, so it reads the credential store
    /// they do, at normal priority (`4`), which what it starts inherits,
    /// where a task's default (`7`) is below normal. Under
    /// `conhost --headless`, which opens no console window, and keeps the
    /// task running while a process that took over from the first one, after
    /// an update, runs on in its console. Without a time limit, and on
    /// battery too.
    pub(crate) fn scheduled_task(&self, user: &str) -> anyhow::Result<String> {
        let user = xml_escape(user);
        let arguments = xml_escape(&format!("--headless {}", self.task_command_line()?));
        let comments: String = self
            .comments()
            .map(|comment| format!("<!-- {comment} -->\n"))
            .collect();
        let description = xml_escape(self.description);
        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
             {comments}\
             <Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
             \x20 <RegistrationInfo>\n\
             \x20   <Description>{description}</Description>\n\
             \x20 </RegistrationInfo>\n\
             \x20 <Triggers>\n\
             \x20   <LogonTrigger>\n\
             \x20     <Enabled>true</Enabled>\n\
             \x20     <UserId>{user}</UserId>\n\
             \x20     {REPETITION}\n\
             \x20   </LogonTrigger>\n\
             \x20   <RegistrationTrigger>\n\
             \x20     <Enabled>true</Enabled>\n\
             \x20     {REPETITION}\n\
             \x20   </RegistrationTrigger>\n\
             \x20 </Triggers>\n\
             \x20 <Principals>\n\
             \x20   <Principal id=\"Author\">\n\
             \x20     <UserId>{user}</UserId>\n\
             \x20     <LogonType>InteractiveToken</LogonType>\n\
             \x20     <RunLevel>LeastPrivilege</RunLevel>\n\
             \x20   </Principal>\n\
             \x20 </Principals>\n\
             \x20 <Settings>\n\
             \x20   <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
             \x20   <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
             \x20   <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
             \x20   <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
             \x20   <Priority>4</Priority>\n\
             \x20 </Settings>\n\
             \x20 <Actions Context=\"Author\">\n\
             \x20   <Exec>\n\
             \x20     <Command>conhost.exe</Command>\n\
             \x20     <Arguments>{arguments}</Arguments>\n\
             \x20   </Exec>\n\
             \x20 </Actions>\n\
             </Task>\n"
        ))
    }

    /// The command line the task's conhost runs: the program and arguments,
    /// through `cmd /c set …&&` only when it has variables to set, as a task
    /// sets none of its own.
    fn task_command_line(&self) -> anyhow::Result<String> {
        let program = utf8(&self.program)?;
        for value in std::iter::once(program)
            .chain(self.args.iter().map(String::as_str))
            .chain(self.environment.iter().map(|(_, value)| value.as_str()))
        {
            // Task Scheduler expands `%NAME%`, cmd ends a quoted value at a
            // quote, and neither carries a line break.
            if value.contains(['"', '%', '\n', '\r']) {
                anyhow::bail!(
                    "a scheduled task cannot run rho with {value:?}, which holds a quote, a percent sign or a line break"
                );
            }
        }
        let run = std::iter::once(quoted(program))
            .chain(self.args.iter().map(|arg| quoted_if_needed(arg)))
            .collect::<Vec<_>>()
            .join(" ");
        if self.environment.is_empty() {
            return Ok(run);
        }
        // `/s`: cmd runs what is between the outer quotes as it is. `/v:off`:
        // it expands no `!NAME!`, whatever the registry turns on. A quoted
        // `set "NAME=value"` sets exactly what is between its quotes.
        let set: String = self
            .environment
            .iter()
            .map(|(name, value)| format!("set \"{name}={value}\"&& "))
            .collect();
        Ok(format!("cmd.exe /d /v:off /s /c \"{set}{run}\""))
    }
}

/// How often a task starts its program again while none runs, which is also
/// how long one that stopped waits for it: the shortest repetition Task
/// Scheduler takes (`Interval`, at least one minute, in its task schema).
const REPETITION: &str = "<Repetition>\n\
     \x20       <Interval>PT1M</Interval>\n\
     \x20       <StopAtDurationEnd>false</StopAtDurationEnd>\n\
     \x20     </Repetition>";

/// Escapes `value` for a double-quoted systemd setting: backslashes and
/// quotes, `%` specifiers, and, where the setting expands them, `$`
/// variables.
fn systemd_escape(value: &str, expands_variables: bool) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '%' => escaped.push_str("%%"),
            '$' if expands_variables => escaped.push_str("$$"),
            '\n' => escaped.push_str("\\n"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// `arg` quoted as a Windows program reads it back from a command line. It
/// holds no quote ([`Definition::task_command_line`] refuses one), so only
/// the backslashes before the closing quote need doubling.
fn quoted(arg: &str) -> String {
    let trailing = arg.len() - arg.trim_end_matches('\\').len();
    format!("\"{arg}{}\"", "\\".repeat(trailing))
}

/// `arg` as it is, or [`quoted`] when it is empty or holds a space or a
/// character cmd would take as an operator.
fn quoted_if_needed(arg: &str) -> String {
    if arg.is_empty() || arg.contains([' ', '\t', '&', '|', '<', '>', '^', '(', ')']) {
        quoted(arg)
    } else {
        arg.to_owned()
    }
}

pub(crate) fn utf8(path: &Path) -> anyhow::Result<&str> {
    path.to_str().with_context(|| {
        format!(
            "{} is not UTF-8, which a service file cannot hold",
            path.display()
        )
    })
}
