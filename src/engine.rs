//! Looks at the open apps every few seconds, puts one to sleep when memory is short, and wakes it when it is needed.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::apps::{App, Sleep};
use crate::rules::{self, Facts};
use crate::system::{self, Freezer, Owned, Process};

const TRY_FOR: Duration = Duration::from_secs(60);

pub struct Options {
    pub unused: Duration,
    /// Act as if memory is always short.
    pub always: bool,
    /// Touch only the app that this process belongs to. For testing next to your real apps.
    pub only: Option<u32>,
}

struct Open {
    app: App,
    /// The first process and everything it started that belongs to the app.
    pids: Vec<u32>,
    facts: Facts,
    used: Instant,
    activity: rules::Activity,
    network: Option<u32>,
    monitored: Vec<(u32, u64)>,
    asleep: Option<Asleep>,
}

struct Asleep {
    _frozen: Vec<Owned>,
    freed: u64,
    until: Option<Instant>,
}

/// An app is known by its first process and when that started, because Windows reuses process numbers.
type Id = (u32, u64);

pub struct Engine {
    apps: Vec<App>,
    freezer: Freezer,
    options: Options,
    open: HashMap<Id, Open>,
    trying: Option<App>,
    pub paused: bool,
}

impl Engine {
    pub fn new(apps: Vec<App>, freezer: Freezer, options: Options) -> Self {
        Self { apps, freezer, options, open: HashMap::new(), trying: None, paused: false }
    }

    /// One round. Call it every few seconds.
    pub fn tick(&mut self) {
        if self.look().is_err() {
            // We cannot tell what is in use, so nothing should be asleep.
            return self.wake_all();
        }
        let now = Instant::now();
        for o in self.open.values_mut() {
            let over = o.asleep.as_ref().is_some_and(|a| a.until.is_some_and(|t| now >= t));
            if o.asleep.is_some() && (over || o.facts.in_view || o.facts.sound || !o.facts.has_window) {
                o.wake();
            }
        }
        if self.trying.is_some() && !self.open.values().any(|o| o.asleep.as_ref().is_some_and(|a| a.until.is_some())) {
            self.trying = None;
        }
        let (free, total) = system::memory();
        if !self.paused && (self.options.always || rules::memory_is_short(free, total)) {
            let awake: Vec<_> =
                self.open.iter().filter(|(_, o)| o.asleep.is_none()).map(|(id, o)| (*id, o.facts.clone())).collect();
            if let Some(id) = rules::next_to_sleep(&awake, self.options.unused) {
                self.sleep(id, None);
            }
        }
    }

    /// Finds the open apps and learns about each one.
    pub fn look(&mut self) -> windows::core::Result<()> {
        let processes = system::processes()?;
        let windows = system::windows();
        // If Windows will not say who plays sound, treat every app as playing.
        let sound = system::using_sound().ok();
        let tree = Tree::new(&processes);
        let now = Instant::now();
        let mut open = HashMap::new();
        for p in &processes {
            let known = self.trying.iter().chain(&self.apps).find(|a| a.exe.eq_ignore_ascii_case(&p.exe));
            let Some(app) = known.filter(|_| tree.is_first(p)) else { continue };
            let Some(start) = tree.started(p.pid) else { continue };
            let (pids, runs_others) = tree.members(p, app);
            if self.options.only.is_some_and(|only| !pids.contains(&only)) {
                continue;
            }
            let id = (p.pid, start);
            let mut o = self.open.remove(&id).unwrap_or_else(|| Open::new(app, now));
            o.app = app.clone();
            let any = |set: &HashSet<u32>| pids.iter().any(|p| set.contains(p));
            if any(&windows.in_view) {
                o.used = now;
            }
            o.measure_activity(&pids, now);
            o.facts = Facts {
                allowed: app.sleep == Sleep::Yes,
                has_window: any(&windows.openable),
                in_view: any(&windows.in_view),
                sound: sound.as_ref().is_none_or(any),
                runs_others,
                helpers: pids.iter().filter(|p| !windows.owners.contains(p)).count(),
                unused: now - o.used,
                quiet: o.activity.quiet(now),
            };
            o.pids = pids;
            open.insert(id, o);
        }
        // Whatever is left in the old map has closed. Dropping it lets go of its processes.
        self.open = open;
        Ok(())
    }

    fn sleep(&mut self, id: Id, until: Option<Instant>) -> Option<(usize, u64)> {
        let o = self.open.get_mut(&id)?;
        // Look at the windows once more: an app that opened one since the last look must not freeze.
        let windows = system::windows();
        if o.pids.iter().any(|p| windows.in_view.contains(p)) {
            return None;
        }
        let helpers: Vec<u32> = o.pids.iter().copied().filter(|p| !windows.owners.contains(p)).collect();
        let ram = |pids: &[u32]| pids.iter().map(|p| system::private_ram(*p)).sum::<u64>();
        let before = ram(&helpers);
        let frozen: Vec<Owned> = helpers.iter().filter_map(|p| self.freezer.freeze(*p)).collect();
        let result = (frozen.len(), before.saturating_sub(ram(&helpers)));
        if frozen.is_empty() {
            return None;
        }
        o.asleep = Some(Asleep { _frozen: frozen, freed: result.1, until });
        Some(result)
    }

    /// Call this when a window of this process comes to the front.
    pub fn wake_owner_of_window(&mut self, pid: u32) {
        self.open.values_mut().filter(|o| o.pids.contains(&pid)).for_each(Open::wake);
    }

    pub fn wake_all(&mut self) {
        self.open.values_mut().for_each(Open::wake);
    }

    /// One line for each open app we know.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .open
            .values()
            .map(|o| match (&o.asleep, o.facts.must_stay_awake()) {
                (Some(a), _) => format!("{}: asleep, {} MB moved out", o.app.name, a.freed >> 20),
                (None, Some(why)) => format!("{}: {why}", o.app.name),
                (None, None) => {
                    format!("{}: can sleep, unused for {} min", o.app.name, o.facts.unused.as_secs() / 60)
                }
            })
            .collect();
        lines.sort();
        lines.dedup();
        lines
    }

    /// Programs with a window that someone could try to sleep. Leaves out Windows' own programs and this one.
    pub fn can_try(&self) -> Vec<String> {
        let Ok(processes) = system::processes() else { return vec![] };
        let openable = system::windows().openable;
        let windows_folder = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase() + r"\";
        let mut names: Vec<String> = processes
            .iter()
            .filter(|p| p.pid != std::process::id() && openable.contains(&p.pid))
            .filter(|p| system::path(p.pid).is_some_and(|path| !path.to_lowercase().starts_with(&windows_folder)))
            .map(|p| p.exe.clone())
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }

    /// Puts any app to sleep for a minute, so a person can see whether it wakes properly. Returns what to tell them.
    pub fn try_app(&mut self, exe: &str) -> String {
        self.wake_all();
        self.trying = Some(App {
            name: exe.trim_end_matches(".exe").into(),
            exe: exe.into(),
            helpers: vec!["msedgewebview2.exe".into(), "crashpad_handler.exe".into()],
            sleep: Sleep::Yes,
            breaks: String::new(),
            tested: None,
        });
        if self.look().is_err() {
            return "Windows did not say what is open. Please try again.".into();
        }
        let Some((id, facts)) = self
            .open
            .iter()
            .filter(|(_, o)| o.app.exe.eq_ignore_ascii_case(exe))
            .max_by_key(|(_, o)| o.facts.has_window)
            .map(|(id, o)| (*id, o.facts.clone()))
        else {
            return format!("{exe} is not open.");
        };
        if facts.in_view {
            return format!("{exe} is on screen. Minimize it, then try again.");
        }
        if let Some(why) = facts.must_stay_awake() {
            return format!("{exe} cannot sleep now: {why}.");
        }
        match self.sleep(id, Some(Instant::now() + TRY_FOR)) {
            Some((n, freed)) => {
                format!("{exe} sleeps for 1 minute: {n} processes, {} MB moved out. Open it to wake it.", freed >> 20)
            }
            None => format!("Windows did not let us put {exe} to sleep."),
        }
    }
}

impl Open {
    fn new(app: &App, now: Instant) -> Self {
        let facts = Facts {
            allowed: false,
            has_window: false,
            in_view: false,
            sound: false,
            runs_others: false,
            helpers: 0,
            unused: Duration::ZERO,
            quiet: Duration::ZERO,
        };
        Self {
            app: app.clone(),
            pids: vec![],
            facts,
            used: now,
            activity: rules::Activity::default(),
            network: None,
            monitored: vec![],
            asleep: None,
        }
    }

    /// Measures the network helper, or the whole app when it has none.
    fn measure_activity(&mut self, pids: &[u32], now: Instant) {
        if self.network.is_none_or(|p| !pids.contains(&p)) && pids != self.pids {
            self.network = pids.iter().copied().find(|p| system::is_network_helper(*p));
        }
        let mut monitored: Vec<_> = match self.network {
            Some(p) => vec![p],
            None => pids.to_vec(),
        }
        .into_iter()
        .filter_map(|p| system::started(p).map(|start| (p, start)))
        .collect();
        monitored.sort_unstable();
        if monitored != self.monitored {
            self.activity.reset_samples();
            self.monitored = monitored;
        }
        let counters = if self.monitored.is_empty() {
            None
        } else {
            self.monitored.iter().try_fold(rules::Io::default(), |mut total, (pid, _)| {
                let (read, write) = system::io_bytes(*pid)?;
                total.read = total.read.checked_add(read)?;
                total.write = total.write.checked_add(write)?;
                Some(total)
            })
        };
        self.activity.observe(now, counters);
    }

    fn wake(&mut self) {
        if self.asleep.take().is_some() {
            self.used = Instant::now();
        }
    }
}

/// Which process started which.
struct Tree<'a> {
    by_pid: HashMap<u32, &'a Process>,
    children: HashMap<u32, Vec<&'a Process>>,
}

impl<'a> Tree<'a> {
    fn new(processes: &'a [Process]) -> Self {
        let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
        for p in processes {
            children.entry(p.parent).or_default().push(p);
        }
        Self { by_pid: processes.iter().map(|p| (p.pid, p)).collect(), children }
    }

    fn started(&self, pid: u32) -> Option<u64> {
        system::started(pid)
    }

    /// Is `child` really started by `parent`, and not by an older process with the same number?
    fn is_child(&self, parent: u32, child: u32) -> bool {
        matches!((self.started(parent), self.started(child)), (Some(p), Some(c)) if p <= c)
    }

    /// Not started by another process of the same app.
    fn is_first(&self, p: &Process) -> bool {
        self.by_pid
            .get(&p.parent)
            .is_none_or(|parent| !parent.exe.eq_ignore_ascii_case(&p.exe) || !self.is_child(parent.pid, p.pid))
    }

    /// The app's processes, and whether it also runs programs that are not part of it.
    fn members(&self, first: &Process, app: &App) -> (Vec<u32>, bool) {
        let (mut pids, mut others, mut next) = (vec![first.pid], false, 0);
        while next < pids.len() {
            let parent = pids[next];
            for child in self.children.get(&parent).into_iter().flatten() {
                if pids.contains(&child.pid) || !self.is_child(parent, child.pid) {
                    continue;
                } else if app.owns(&child.exe) {
                    pids.push(child.pid);
                } else {
                    others = true;
                }
            }
            next += 1;
        }
        (pids, others)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strangers_child_is_not_ours() {
        // This test process is younger than its parent, so the pair is real one way round and impossible the other way.
        let all = system::processes().unwrap();
        let me = all.iter().find(|p| p.pid == std::process::id()).unwrap();
        let tree = Tree::new(&all);
        assert!(tree.is_child(me.parent, me.pid));
        assert!(!tree.is_child(me.pid, me.parent));
        assert!(tree.is_first(me));
    }
}
