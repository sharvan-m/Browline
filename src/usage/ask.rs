//! Asks Claude Code's own program for the limits, now and then and hidden:
//! `claude -p "/usage"`, which costs nothing and starts no conversation.

use std::ffi::OsString;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NEW_CONSOLE, CREATE_NO_WINDOW};

use super::{File, Window};
use crate::events::{AppEvent, EventSender};
use crate::tools::libre::Job;

const EVERY: Duration = Duration::from_secs(5 * 60);
const EVERY_SAVING: Duration = Duration::from_secs(15 * 60);
const EVERY_FAILING: Duration = Duration::from_secs(30 * 60);
/// The first look after the start, once the PC has settled.
const FIRST: Duration = Duration::from_secs(4);
/// Opening the island asks again when the last answer is older.
const OPENED: Duration = Duration::from_secs(2 * 60);
/// Nobody there: no need to ask.
const AWAY_MS: u32 = 10 * 60 * 1000;
const LIMIT: Duration = Duration::from_secs(45);
const MAX_BYTES: u64 = 64 * 1024;

/// How asking went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    Fine,
    /// Not asked yet.
    Asking,
    SignedOut,
    /// There is no Claude Code on this PC.
    Missing,
    /// It answered, without limits Browline can read.
    NoLimits,
    /// It took too long or couldn't run.
    NoAnswer,
}

enum Wish {
    /// The island was opened.
    Opened,
    Now,
}

static SAY: Mutex<Say> = Mutex::new(Say::Asking);
static THREAD: Mutex<Option<Sender<Wish>>> = Mutex::new(None);
/// Held while the program runs, so there is only ever one.
static ONE: Mutex<()> = Mutex::new(());

pub fn say() -> Say {
    *SAY.lock().unwrap_or_else(|e| e.into_inner())
}

fn set(say: Say) {
    *SAY.lock().unwrap_or_else(|e| e.into_inner()) = say;
}

/// Starts or stops asking, as the setting says.
pub fn sync(on: bool, tx: &EventSender) {
    let mut thread = THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if !on {
        // Without its sender the thread ends.
        *thread = None;
    } else if thread.is_none() {
        let (ask, wishes) = channel();
        let tx = tx.clone();
        set(Say::Asking);
        match std::thread::Builder::new().name("claude-usage".into()).spawn(move || watch(&wishes, &tx)) {
            Ok(_) => *thread = Some(ask),
            Err(e) => crate::log::debug(&format!("claude usage thread failed: {e}")),
        }
    }
}

fn wish(w: Wish) -> bool {
    THREAD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|ask| ask.send(w).is_ok())
}

pub fn opened() {
    wish(Wish::Opened);
}

pub fn check_now() {
    // Before it is sent: the answer must not be written over.
    let was = say();
    set(Say::Asking);
    if !wish(Wish::Now) {
        set(was);
    }
}

/// How long until the next look; longer each time it fails.
fn pause(failed: u32, saving: bool) -> Duration {
    let every = if saving { EVERY_SAVING } else { EVERY };
    (every * 2u32.pow(failed.min(3))).min(EVERY_FAILING)
}

fn watch(wishes: &Receiver<Wish>, tx: &EventSender) {
    let (mut due, mut last, mut failed) = (Instant::now() + FIRST, None::<Instant>, 0);
    loop {
        let asked = match wishes.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(Wish::Now) => true,
            Ok(Wish::Opened) if last.is_none_or(|t| t.elapsed() > OPENED) => false,
            Ok(Wish::Opened) => continue,
            Err(RecvTimeoutError::Timeout) if crate::screentime::watch::idle_ms() > AWAY_MS => {
                due = Instant::now() + EVERY;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let dir = crate::config::data_dir();
        let now = super::seconds();
        // The status line has just told.
        let told = super::from_folder(&dir, now);
        let answer = if !asked && told.known() && now.saturating_sub(told.at) < OPENED.as_secs() {
            Ok(None)
        } else {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            find().ok_or(Say::Missing).and_then(|exe| ask(&exe, &dir, LIMIT)).and_then(|text| understand(&text, Utc::now(), &Local)).map(Some)
        };
        // Switched off meanwhile: nothing more is kept.
        let mut more = Vec::new();
        loop {
            match wishes.try_recv() {
                Ok(w) => more.push(w),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
        last = Some(Instant::now());
        match answer {
            Ok(new) => {
                failed = 0;
                set(Say::Fine);
                if let Some(f) = new.filter(|f| f.at >= super::from_folder(&dir, now).at)
                    && let Err(e) = keep(&dir, &f)
                {
                    crate::log::debug(&format!("claude usage not kept: {e}"));
                }
            }
            Err(say) => {
                failed += 1;
                set(say);
            }
        }
        due = Instant::now() + pause(failed, crate::controls::system::energy_saver() == Some(true));
        tx.send(AppEvent::ClaudeUsage);
    }
}

/// Under a name of its own first: the status line writes the same file.
fn keep(dir: &Path, f: &File) -> std::io::Result<()> {
    let made = dir.join(format!("claude-usage.json.browline-{}.tmp", std::process::id()));
    std::fs::write(&made, serde_json::to_vec(f)?)?;
    std::fs::rename(&made, dir.join("claude-usage.json")).inspect_err(|_| {
        let _ = std::fs::remove_file(&made);
    })
}

/// Claude Code's program, by its full path.
fn find() -> Option<PathBuf> {
    find_in(std::env::var_os("USERPROFILE").map(PathBuf::from), std::env::var_os("PATH").unwrap_or_default())
}

fn find_in(home: Option<PathBuf>, path: OsString) -> Option<PathBuf> {
    // The Claude app for the desktop has the same name and would open.
    let app = |d: &Path| d.components().any(|c| ["windowsapps", "anthropicclaude"].contains(&c.as_os_str().to_string_lossy().to_lowercase().as_str()));
    let own = home.map(|h| h.join(".local").join("bin"));
    let others = std::env::split_paths(&path).filter(|d| !app(d)).collect::<Vec<_>>();
    own.into_iter().chain(others).filter(|d| d.is_absolute()).map(|d| d.join("claude.exe")).find(|f| f.is_file())
}

/// Whether the program must not get the variable `name`. Started from a Claude
/// session, Browline has that session's, with which it counts as signed out.
fn not_for_it(name: &str, in_session: bool) -> bool {
    let name = name.to_uppercase();
    in_session && (name.starts_with("CLAUDE") || name.starts_with("ANTHROPIC"))
}

fn command(exe: &Path, dir: &Path) -> Command {
    let mut run = Command::new(exe);
    let in_session = ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_CHILD_SESSION"].iter().any(|n| std::env::var_os(n).is_some());
    for (name, _) in std::env::vars_os() {
        if not_for_it(&name.to_string_lossy(), in_session) {
            run.env_remove(name);
        }
    }
    // Its times are to be in this PC's zone.
    run.env_remove("TZ").current_dir(dir);
    run
}

/// What the program prints. It and all it started end with `limit`.
fn ask(exe: &Path, dir: &Path, limit: Duration) -> Result<String, Say> {
    let mut run = command(exe, dir);
    run.args(["-p", "/usage", "--no-session-persistence", "--strict-mcp-config", "--setting-sources", "project"]);
    // Updating itself is not for a short look.
    run.env("DISABLE_AUTOUPDATER", "1");
    answer(run, limit)
}

fn answer(mut run: Command, limit: Duration) -> Result<String, Say> {
    let failed = |e: &dyn std::fmt::Display| {
        crate::log::debug(&format!("asking claude failed: {e}"));
        Say::NoAnswer
    };
    let job = Job::new().map_err(|e| failed(&e))?;
    run.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0);
    let mut child = run.spawn().map_err(|e| failed(&e))?;
    if let Err(e) = job.add(child.as_raw_handle()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed(&e));
    }
    let (tx, rx) = channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = out.take(MAX_BYTES).read_to_end(&mut text);
            let _ = tx.send(text);
        });
    }
    let text = rx.recv_timeout(limit);
    // Ends the program and all it started, done or not.
    drop(job);
    let _ = child.wait();
    text.map(|t| String::from_utf8_lossy(&t).into_owned()).map_err(|_| failed(&"it took too long"))
}

/// Reads the program's words. They are English whatever the PC's language.
fn understand<Z: TimeZone>(text: &str, now: DateTime<Utc>, zone: &Z) -> Result<File, Say> {
    let limit = |title: &str| {
        text.lines().find_map(|l| {
            let rest = l.trim().strip_prefix(title)?.strip_prefix(':')?;
            let (n, after) = rest.split_once("% used")?;
            let used_percentage: f32 = n.trim().parse().ok()?;
            let resets_at = after.split_once("resets ").and_then(|(_, t)| moment(t, now, zone)).map_or(0, |t| t.timestamp().max(0) as u64);
            used_percentage.is_finite().then_some(Window { used_percentage, resets_at })
        })
    };
    let f = File { five_hour: limit("Current session"), seven_day: limit("Current week (all models)"), at: now.timestamp().max(0) as u64 };
    if f.five_hour.is_some() || f.seven_day.is_some() {
        return Ok(f);
    }
    // Without a plan's sign-in it says so, or only counts what the run cost.
    let signed_out = ["Not logged in", "/login", "Total cost:"].iter().any(|w| text.contains(w));
    Err(if signed_out { Say::SignedOut } else { Say::NoLimits })
}

/// "Dec 28, 11:30am (Asia/Calcutta)", "Jan 2, 2027, 6am (UTC)" or "9:40pm".
/// The zone it names is the PC's own, `zone`.
fn moment<Z: TimeZone>(s: &str, now: DateTime<Utc>, zone: &Z) -> Option<DateTime<Utc>> {
    let here = now.with_timezone(zone).naive_local();
    let back = |t: NaiveDateTime| zone.from_local_datetime(&t).earliest().map(|t| t.with_timezone(&Utc));
    let words = s.split('(').next()?.trim().replace(" at ", ", ");
    let parts: Vec<&str> = words.split(',').map(str::trim).collect();
    let time = clock(parts.last()?)?;
    if parts.len() == 1 {
        let t = here.date().and_time(time);
        return back(if t < here { t + chrono::Duration::days(1) } else { t });
    }
    let (month, day) = parts[0].split_once(' ')?;
    let month = month.parse::<chrono::Month>().ok()?.number_from_month();
    let year = if parts.len() > 2 { parts[1].parse().ok()? } else { here.year() };
    back(NaiveDate::from_ymd_opt(year, month, day.trim().parse().ok()?)?.and_time(time))
}

/// "11:30am", "6 PM".
fn clock(s: &str) -> Option<NaiveTime> {
    let s = s.to_lowercase();
    let (time, late) = s.strip_suffix("pm").map(|t| (t, 12)).or_else(|| s.strip_suffix("am").map(|t| (t, 0)))?;
    let (h, m) = time.trim().split_once(':').unwrap_or((time.trim(), "0"));
    let h: u32 = h.parse().ok().filter(|h| (1..=12).contains(h))?;
    NaiveTime::from_hms_opt(h % 12 + late, m.parse().ok()?, 0)
}

/// Opens Claude Code's own sign-in in a window of its own, and looks again
/// once that is done.
pub fn sign_in() {
    let Some(exe) = find() else { return check_now() };
    let home = std::env::var_os("USERPROFILE").map_or_else(crate::config::data_dir, PathBuf::from);
    let mut run = command(&exe, &home);
    run.args(["auth", "login"]).creation_flags(CREATE_NEW_CONSOLE.0);
    match run.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
                check_now();
            });
        }
        Err(e) => crate::log::debug(&format!("claude sign-in failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::{Asia::Kolkata, UTC};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 27, 15, 10, 0).unwrap()
    }

    fn at(d: u32, h: u32, m: u32) -> u64 {
        Utc.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap().timestamp() as u64
    }

    /// As Claude Code 2.1.291 words it.
    const SIGNED_IN: &str = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 67% used \u{B7} resets Dec 27, 9:40pm (Asia/Calcutta)\nCurrent week (all models): 40% used \u{B7} resets Dec 28, 11:30am (Asia/Calcutta)\nCurrent week (Sonnet only): 3% used \u{B7} resets Dec 28, 11:30am (Asia/Calcutta)\n\nWhat's contributing to your limits usage?\nLast 24h: 12% used elsewhere";

    #[test]
    fn signed_in_both_limits_and_their_resets_are_read() {
        let f = understand(SIGNED_IN, now(), &Kolkata).unwrap();
        assert_eq!(f.five_hour, Some(Window { used_percentage: 67.0, resets_at: at(27, 16, 10) }));
        assert_eq!(f.seven_day, Some(Window { used_percentage: 40.0, resets_at: at(28, 6, 0) }));
        assert_eq!(f.at, now().timestamp() as u64);
    }

    #[test]
    fn one_limit_may_be_missing_or_have_no_reset() {
        let f = understand("Current week (all models): 40% used \u{B7} resets Dec 28, 11:30am (Asia/Calcutta)", now(), &Kolkata).unwrap();
        assert!(f.five_hour.is_none() && f.seven_day.is_some());
        // As it really was, with other percentages after it.
        let real = "Current session: 13% used \u{B7} resets Dec 28, 2:40am (Asia/Kolkata)\nCurrent week (all models): 45% used \u{B7} resets Dec 28, 11:30am (Asia/Kolkata)\n\n94% of your usage was at >150k context";
        let f = understand(real, now(), &Kolkata).unwrap();
        assert_eq!((f.five_hour.unwrap().used_percentage, f.seven_day.unwrap().used_percentage), (13.0, 45.0));
        let f = understand("Current session: 0% used\r\n", now(), &Kolkata).unwrap();
        assert_eq!((f.five_hour, f.seven_day), (Some(Window { used_percentage: 0.0, resets_at: 0 }), None));
    }

    #[test]
    fn signed_out_and_unknown_answers_are_told_apart() {
        // The first is what it really printed.
        assert_eq!(understand("Not logged in \u{B7} Please run /login\n", now(), &Kolkata), Err(Say::SignedOut));
        assert_eq!(understand("Total cost:            $0.0000\nTotal duration (API):  0s", now(), &Kolkata), Err(Say::SignedOut));
        for s in ["", "You are currently using your subscription to power your Claude Code usage", "Current session: lots", "Usage: 5"] {
            assert_eq!(understand(s, now(), &Kolkata), Err(Say::NoLimits), "{s}");
        }
    }

    #[test]
    fn times_are_read_in_their_zone() {
        let t = |s, zone: &chrono_tz::Tz| moment(s, now(), zone).map(|t| t.timestamp() as u64);
        assert_eq!(t("Dec 28, 6am (UTC)", &UTC), Some(at(28, 6, 0)));
        assert_eq!(t("Dec 28 at 11:30 AM (Asia/Kolkata)", &Kolkata), Some(at(28, 6, 0)));
        assert_eq!(t("9:40pm (Asia/Calcutta)", &Kolkata), Some(at(27, 16, 10)));
        assert_eq!(t("1:00am (UTC)", &UTC), Some(at(28, 1, 0)), "the next one");
        assert_eq!(t("Dec 31, 12am (UTC)", &UTC), Some(at(31, 0, 0)));
        assert_eq!(t("Jan 2, 2027, 6am (UTC)", &UTC), Some(at(31, 6, 0) + 2 * 86400));
        assert_eq!(t("soon", &UTC), None);
        assert_eq!(t("Dec 41, 6am (UTC)", &UTC), None);
        assert_eq!(t("Dec 28, 13pm (UTC)", &UTC), None);
    }

    #[test]
    fn the_program_is_found_by_its_full_path_and_never_the_desktop_app() {
        let dir = std::env::temp_dir().join(format!("browline-find-{}", std::process::id()));
        let put = |d: &Path| {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("claude.exe"), b"").unwrap();
        };
        let (home, other, app) = (dir.join("home"), dir.join("other"), dir.join("WindowsApps"));
        put(&app);
        let path = |all: &[&Path]| std::env::join_paths(all).unwrap();
        assert_eq!(find_in(Some(home.clone()), path(&[&app, Path::new("."), &other])), None);
        put(&other);
        assert_eq!(find_in(Some(home.clone()), path(&[&app, &other])), Some(other.join("claude.exe")));
        put(&home.join(".local").join("bin"));
        assert_eq!(find_in(Some(home.clone()), path(&[&other])), Some(home.join(".local").join("bin").join("claude.exe")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_that_hangs_is_ended_with_all_it_started() {
        let cmd = crate::controls::system::system32("cmd.exe").unwrap();
        let mut slow = Command::new(&cmd);
        slow.args(["/c", "ping -n 30 127.0.0.1"]);
        let since = Instant::now();
        assert_eq!(answer(slow, Duration::from_millis(700)), Err(Say::NoAnswer));
        assert!(since.elapsed() < Duration::from_secs(8));
        let mut quick = Command::new(&cmd);
        quick.args(["/c", "echo Not logged in"]);
        assert_eq!(answer(quick, LIMIT).unwrap().trim(), "Not logged in");
        assert_eq!(answer(Command::new(r"C:\no such\claude.exe"), LIMIT), Err(Say::NoAnswer));
    }

    #[test]
    fn a_sessions_own_variables_stay_out() {
        assert!(not_for_it("ANTHROPIC_BASE_URL", true) && not_for_it("claudecode", true));
        assert!(!not_for_it("PATH", true) && !not_for_it("CLAUDE_CONFIG_DIR", false));
    }

    #[test]
    fn it_asks_less_often_when_it_fails_or_power_is_short() {
        assert_eq!(pause(0, false), EVERY);
        assert_eq!(pause(0, true), EVERY_SAVING);
        assert_eq!(pause(1, false), 2 * EVERY);
        assert_eq!(pause(40, true), EVERY_FAILING);
    }

    #[test]
    fn what_is_kept_is_read_again() {
        let dir = std::env::temp_dir().join(format!("browline-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        keep(&dir, &understand(SIGNED_IN, now(), &Kolkata).unwrap()).unwrap();
        let u = super::super::from_folder(&dir, now().timestamp() as u64);
        assert_eq!((u.five_hour.map(|l| l.used), u.week.map(|l| l.used)), (Some(67), Some(40)));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing left over");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The real program, as this PC has it: NP_REAL=1.
    #[test]
    #[ignore]
    fn the_real_program_answers() {
        let exe = find().expect("claude.exe");
        let since = Instant::now();
        let text = ask(&exe, &std::env::temp_dir(), LIMIT);
        println!("{:?}\n{text:?}\n{:?}", since.elapsed(), text.clone().map(|t| understand(&t, Utc::now(), &Local)));
        assert!(text.is_ok());
    }
}
