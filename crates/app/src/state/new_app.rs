//! "Nova aplikacija": the four steps of planning a new app (idea → architecture → UI mockup →
//! build), which of them are done (from the files under `docs/`), the prompts that start each
//! step through the user-level skills, and the folders the flow was started in.

use crate::storage;
use mymux_core::t;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Idea,
    Architecture,
    Mockup,
    Build,
}

pub const STEPS: [Step; 4] = [Step::Idea, Step::Architecture, Step::Mockup, Step::Build];

pub const BRIEF: &str = "docs/brief.md";
pub const ARCHITECTURE_MD: &str = "docs/architecture.md";
pub const ARCHITECTURE_HTML: &str = "docs/architecture.html";
pub const MOCKUP_HTML: &str = "docs/mockups/index.html";

impl Step {
    pub fn label(self) -> String {
        match self {
            Step::Idea => t("Ideja"),
            Step::Architecture => t("Arhitektura"),
            Step::Mockup => t("UI maketa"),
            Step::Build => t("Izrada"),
        }
    }

    /// The file whose presence marks the step as done (the build has none: it is remembered).
    pub fn artifact(self) -> Option<&'static str> {
        match self {
            Step::Idea => Some(BRIEF),
            Step::Architecture => Some(ARCHITECTURE_MD),
            Step::Mockup => Some(MOCKUP_HTML),
            Step::Build => None,
        }
    }

    /// What the step shows in the browser panel, if it made something to look at.
    pub fn viewable(self) -> Option<&'static str> {
        match self {
            Step::Architecture => Some(ARCHITECTURE_HTML),
            Step::Mockup => Some(MOCKUP_HTML),
            _ => None,
        }
    }
}

/// The message that runs a step. The skills answer in the user's language; the prompts name the
/// skill so it is used even where slash commands of skills are not available.
pub fn step_prompt(step: Step, idea: &str) -> String {
    match step {
        Step::Idea => {
            let idea = idea.trim();
            let what = if idea.is_empty() { String::new() } else { format!("\n\nIdeja: {idea}") };
            format!("Nova aplikacija u ovoj mapi. Pokreni skill `app-brief` (korak 1: Ideja): kratki intervju s ponuđenim odgovorima, pa napiši docs/brief.md. Odgovaraj u stilu skilla `kratko`.{what}")
        }
        Step::Architecture => "Pokreni skill `architecture` (korak 2: Arhitektura) na temelju docs/brief.md: dijagrami u docs/architecture.md, odluke kao izbori, ADR-ovi u docs/adr/, pa otvori docs/architecture.html u browser panelu. Odgovaraj u stilu skilla `kratko`.".into(),
        Step::Mockup => "Pokreni skill `ui-mockup` (korak 3: UI maketa): mapa ekrana i klikabilni wireframe s lažnim podacima u docs/mockups/, pa otvori docs/mockups/index.html u browser panelu. Odgovaraj u stilu skilla `kratko`.".into(),
        Step::Build => build_prompt(),
    }
}

/// Step 4 in the same conversation, until the lead/worker mode takes it over (see `actions::start_build`).
pub fn build_prompt() -> String {
    "Korak 4: Izrada. Izgradi aplikaciju prema docs/brief.md, docs/architecture.md, docs/adr/ i docs/mockups/. \
Podijeli posao po modulima iz arhitekture (tablica \"Moduli\"): za svaki modul plan, izrada, testovi; svaki modul (ili skupinu malih modula) daj svom radniku alatom worker_spawn, s ovisnostima prema arhitekturi, i prati ih preko report_status. \
Zaslone napravi kako su u maketi (docs/mockups/index.html), ali u stvarnom stacku iz ADR-ova. \
Na kraju svakog modula i na kraju izrade javi u stilu skilla `kratko` (Ishod / Trebaš odlučiti / Rizici / Nije isprobano / Detalji)."
        .into()
}

/// Which steps have their artifact in `cwd`; the build counts as done once it was started.
pub fn done_steps(cwd: &Path, build_started: bool) -> [bool; 4] {
    STEPS.map(|s| match s.artifact() {
        Some(f) => cwd.join(f).is_file(),
        None => build_started,
    })
}

/// The step to suggest next: the first one not done.
pub fn next_step(done: &[bool; 4]) -> Option<Step> {
    STEPS.iter().zip(done).find(|(_, d)| !**d).map(|(s, _)| *s)
}

/// The folder a new app goes in: `parent/name`, or `parent` itself when no name is given.
pub fn project_dir(parent: &str, name: &str) -> Option<PathBuf> {
    let parent = parent.trim();
    if parent.is_empty() {
        return None;
    }
    let name = name.trim().trim_matches(|c| c == '/' || c == '\\');
    if name.is_empty() {
        return Some(PathBuf::from(parent));
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || name == "." || name == ".." {
        return None;
    }
    Some(Path::new(parent).join(name))
}

/// Creates the folder (if new) and, when asked and it is not a repository yet, runs `git init`.
/// Returns whether a repository was created.
pub fn prepare_folder(dir: &Path, git_init: bool) -> anyhow::Result<bool> {
    std::fs::create_dir_all(dir)?;
    if !git_init || dir.join(".git").exists() {
        return Ok(false);
    }
    let mut cmd = std::process::Command::new("git");
    cmd.arg("init").arg("-q").current_dir(dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output()?;
    if !out.status.success() {
        anyhow::bail!("git init: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(true)
}

const KEY: &str = "mymux.newApps";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AppProject {
    #[serde(default)]
    pub build_started: bool,
    /// The stepper was closed for this folder.
    #[serde(default)]
    pub hidden: bool,
}

fn norm(cwd: &str) -> String {
    cwd.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn read_all() -> BTreeMap<String, AppProject> {
    storage::get_json(KEY).unwrap_or_default()
}

fn update(cwd: &str, f: impl FnOnce(&mut AppProject)) {
    let mut all = read_all();
    f(all.entry(norm(cwd)).or_default());
    storage::set_json(KEY, &all);
}

/// The folder's entry when the stepper belongs there: started with "Nova aplikacija", or a
/// folder that already has a brief. None when it was closed or never was an app project.
pub fn project_for(cwd: &str) -> Option<AppProject> {
    if cwd.is_empty() {
        return None;
    }
    match read_all().remove(&norm(cwd)) {
        Some(p) if p.hidden => None,
        Some(p) => Some(p),
        None => Path::new(cwd).join(BRIEF).is_file().then(AppProject::default),
    }
}

pub fn register(cwd: &str) {
    update(cwd, |p| p.hidden = false);
}

pub fn mark_build_started(cwd: &str) {
    update(cwd, |p| p.build_started = true);
}

pub fn hide(cwd: &str) {
    update(cwd, |p| p.hidden = true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_done_by_their_files() {
        let dir = std::env::temp_dir().join(format!("mymux-newapp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs/mockups")).unwrap();
        assert_eq!(done_steps(&dir, false), [false; 4]);
        assert_eq!(next_step(&done_steps(&dir, false)), Some(Step::Idea));
        std::fs::write(dir.join(BRIEF), "# x").unwrap();
        std::fs::write(dir.join(MOCKUP_HTML), "<html>").unwrap();
        let done = done_steps(&dir, false);
        assert_eq!(done, [true, false, true, false]);
        assert_eq!(next_step(&done), Some(Step::Architecture));
        std::fs::write(dir.join(ARCHITECTURE_MD), "# a").unwrap();
        assert_eq!(next_step(&done_steps(&dir, true)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_dir_joins_a_plain_name_only() {
        assert_eq!(project_dir("C:/p", "brojila"), Some(PathBuf::from("C:/p").join("brojila")));
        assert_eq!(project_dir("C:/p", "  "), Some(PathBuf::from("C:/p")));
        assert_eq!(project_dir("", "x"), None);
        assert_eq!(project_dir("C:/p", "a:b"), None);
        assert_eq!(project_dir("C:/p", ".."), None);
    }

    #[test]
    fn prompts_name_their_skill_and_inputs() {
        assert!(step_prompt(Step::Idea, "očitanje brojila").contains("`app-brief`"));
        assert!(step_prompt(Step::Idea, "očitanje brojila").ends_with("Ideja: očitanje brojila"));
        assert!(step_prompt(Step::Architecture, "").contains("`architecture`"));
        assert!(step_prompt(Step::Mockup, "").contains("`ui-mockup`"));
        let build = step_prompt(Step::Build, "");
        for f in ["docs/brief.md", "docs/architecture.md", "docs/adr/", "docs/mockups/", "modulima"] {
            assert!(build.contains(f), "{f}");
        }
    }
}
