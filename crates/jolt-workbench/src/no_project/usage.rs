//! How much memory Jolt and its projects use, and how full the computer's memory and disk are, on this computer's home.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Task, div, px};
use jolt_env::resources::Processes;
use jolt_protocol::{MachineSpace, MachineUsage, ReadMachineUsage};
use jolt_ui::ActiveTheme as _;
use jolt_ui::application_activation::ApplicationActivation;
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::progress_bar::ProgressBar;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::{NoProject, PADDING};
use crate::{OpenProjects, workers};

/// How often it is read while the home or a group shows and Jolt is active.
const INTERVAL: Duration = Duration::from_secs(3);
/// Between the bars, and between each and its text.
const GAP: f32 = 32.;
const LINE_GAP: f32 = 7.;
/// A bar without room for this goes below the others.
const LEAST_WIDTH: f32 = 190.;

pub(super) struct Usage {
    shown: Shown,
    /// Of Jolt, the memory and the disk.
    bars: [Entity<ProgressBar>; 3],
    reading: Option<Task<()>>,
}

/// What the page says.
#[derive(Default, PartialEq)]
struct Shown {
    texts: [Option<SharedString>; 3],
    /// Of a hundred.
    values: [i32; 3],
    /// The memory of the projects whose language servers run.
    projects: HashMap<MachinePathBuf, SharedString>,
}

impl Shown {
    /// `own` is what Jolt uses, with all that it started.
    fn new(own: u64, usage: MachineUsage, projects: Vec<MachinePathBuf>) -> Self {
        let MachineUsage { memory, disk, projects: used } = usage;
        let share =
            |space: Option<MachineSpace>| space.filter(|space| space.total > 0).map_or(0, |space| (space.used * 100 / space.total) as i32);
        let jolt = memory.map(|memory| MachineSpace { used: own, ..memory });
        let projects = projects.into_iter().zip(used).filter(|(_, used)| *used > 0);
        Self {
            texts: [
                (own > 0).then(|| amount(own).into()),
                memory.map(|memory| of_total(memory, GIB).into()),
                disk.map(|disk| of_total(disk, DISK_UNIT).into()),
            ],
            values: [jolt, memory, disk].map(share),
            projects: projects.map(|(root, used)| (root, amount(used).into())).collect(),
        }
    }
}

const GIB: f64 = 1024. * 1024. * 1024.;
/// Of what the system calls a gigabyte of a disk.
const DISK_UNIT: f64 = if cfg!(windows) { GIB } else { 1e9 };

/// A size with one digit after the point at most, and none of three digits.
fn digits(size: f64) -> String {
    let text = if size < 9.95 { format!("{size:.1}") } else { format!("{size:.0}") };
    text.trim_end_matches(".0").to_owned()
}

fn amount(bytes: u64) -> String {
    amount_of(bytes, GIB, 1024.)
}

/// The size of files, in the units that the system tells it in.
pub(super) fn disk_amount(bytes: u64) -> String {
    let text = amount_of(bytes, DISK_UNIT, if cfg!(windows) { 1024. } else { 1000. });
    if text == "0 MB" && bytes > 0 { "< 1 MB".into() } else { text }
}

/// Of a gigabyte of `unit` bytes, which has as many megabytes.
fn amount_of(bytes: u64, unit: f64, megabytes: f64) -> String {
    let size = bytes as f64 / unit;
    if size < 0.95 { format!("{:.0} MB", size * megabytes) } else { format!("{} GB", digits(size)) }
}

fn of_total(space: MachineSpace, unit: f64) -> String {
    format!("{} of {} GB", digits(space.used as f64 / unit), digits(space.total as f64 / unit))
}

impl Usage {
    pub fn new(cx: &mut App) -> Self {
        let bars = [(); 3].map(|()| {
            cx.new(|cx| {
                let mut bar = ProgressBar::default();
                bar.set_value(Some(0), cx);
                bar
            })
        });
        Self { shown: Shown::default(), bars, reading: None }
    }

    /// The memory of a project's language servers.
    pub fn of_project(&self, root: &MachinePath) -> Option<SharedString> {
        self.shown.projects.get(root).cloned()
    }
}

/// The folders of the projects on this computer that are loaded.
fn projects(cx: &App) -> Vec<MachinePathBuf> {
    let projects = cx.try_global::<OpenProjects>().map(|open| open.0.as_slice()).unwrap_or_default();
    let is_here = |project: &&crate::open_projects::OpenProject| project.root.as_local().is_some() && project.workbench.upgrade().is_some();
    projects.iter().filter(is_here).map(|project| project.root.clone()).collect()
}

impl NoProject {
    /// Reads how much is used while the home or a group shows, once if Jolt isn't active.
    pub(super) fn read_usage(&mut self, cx: &mut Context<Self>) {
        self.usage.reading = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(projects)) = this.read_with(cx, |this, cx| this.shows_projects().then(|| projects(cx))) {
                let request = ReadMachineUsage { projects: workers::folders(&projects) };
                let usage = cx.update(|cx| workers::ask_on(&Machine::Local, request, cx));
                let own = cx.background_spawn(async { Processes::now().memory(std::process::id()) });
                let (usage, own) = futures::join!(usage, own);
                let shown = Shown::new(own, usage.unwrap_or_default(), projects);
                let goes_on = this.update(cx, |this, cx| {
                    for (bar, value) in this.usage.bars.iter().zip(shown.values) {
                        bar.update(cx, |bar, cx| bar.set_value(Some(value), cx));
                    }
                    if this.usage.shown != shown {
                        this.usage.shown = shown;
                        cx.notify();
                    }
                    ApplicationActivation::is_active(cx)
                });
                if !goes_on.unwrap_or_default() {
                    return;
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        }));
    }

    pub(super) fn render_usage(&self, cx: &App) -> impl IntoElement + use<> {
        let muted = window_theme::info_foreground(cx.theme());
        let open = match crate::open_project_folders(cx).len() {
            0 => None,
            1 => Some("1 open project".to_owned()),
            count => Some(format!("{count} open projects")),
        };
        let names = [jolt_settings::product_name(), "Memory", "Disk"];
        let shown = names.into_iter().zip(&self.usage.shown.texts).zip(&self.usage.bars).enumerate();
        let parts = shown.map(|(index, ((name, text), bar))| {
            let text = text.iter().map(|text| text.to_string());
            let text: Vec<_> = text.chain(open.clone().filter(|_| index == 0)).collect();
            let line = div().flex().gap(px(4.)).child(div().flex_none().child(name));
            let line = line.when(!text.is_empty(), |line| line.child(div().min_w_0().truncate().text_color(muted).child(text.join(", "))));
            div().flex_1().min_w(px(LEAST_WIDTH)).flex().flex_col().gap(px(LINE_GAP)).child(line).child(bar.clone())
        });
        div().px(px(PADDING)).flex().flex_wrap().gap_x(px(GAP)).gap_y(px(PADDING * 2.)).children(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let gib = |size: f64| (size * GIB) as u64;
        for (size, text) in [(0.31, "317 MB"), (0.96, "1 GB"), (1., "1 GB"), (4.78, "4.8 GB"), (9.97, "10 GB"), (36.2, "36 GB")] {
            assert_eq!(amount(gib(size)), text);
        }
        let files = [(0, "0 MB"), (300_000, "< 1 MB"), (41 << 20, if cfg!(windows) { "41 MB" } else { "43 MB" }), (3 << 30, "3 GB")];
        for (size, text) in files {
            assert_eq!(disk_amount(size).replace("3.2", "3"), text);
        }
        assert_eq!(of_total(MachineSpace { used: gib(21.3), total: gib(36.) }, GIB), "21 of 36 GB");
        assert_eq!(of_total(MachineSpace { used: 610_400_000_000, total: 994_000_000_000 }, 1e9), "610 of 994 GB");
    }
}
