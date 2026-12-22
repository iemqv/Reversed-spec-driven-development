use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::util::{canonical_dir, is_within};

pub const CONFIG_FILE: &str = "eval.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub agent: String,
    pub model: String,
    pub effort: Option<String>,
    pub grill_skills: Option<PathBuf>,
    pub rsdd_repo: Option<PathBuf>,
    #[serde(default)]
    pub agents: BTreeMap<String, AgentSettings>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSettings {
    pub bin: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub provider: Option<String>,
}

impl Config {
    pub fn load(root: &Path) -> Result<Config> {
        let path = root.join(CONFIG_FILE);
        let text = fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}; write it before running", path.display()))?;
        let config: Config =
            toml::from_str(&text).with_context(|| format!("cannot parse {}", path.display()))?;
        if config.model.trim().is_empty() {
            bail!("{}: `model` is empty", path.display());
        }
        Ok(config)
    }

    pub fn agent_settings(&self, name: &str) -> AgentSettings {
        self.agents.get(name).cloned().unwrap_or_default()
    }

    pub fn rsdd_repo(&self) -> Result<PathBuf> {
        let path = self
            .rsdd_repo
            .clone()
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
        canonical_dir(&path, "RSDD repository")
    }
}

pub struct Layout {
    pub root: PathBuf,
    pub cache: PathBuf,
}

impl Layout {
    pub fn open(root: &Path) -> Result<Layout> {
        let root = canonical_dir(root, "evaluation root")?;
        let cache = cache_dir()?;
        if is_within(&cache, &root) || is_within(&root, &cache) {
            bail!(
                "the worktree cache {} and the evaluation root {} must not contain each other",
                cache.display(),
                root.display()
            );
        }
        Ok(Layout { root, cache })
    }

    pub fn refuse_root_inside(&self, repo: &Path, what: &str) -> Result<()> {
        if is_within(&self.root, repo) {
            bail!(
                "the evaluation root {} lies inside the {what} {}; choose a root outside it",
                self.root.display(),
                repo.display()
            );
        }
        if is_within(&self.cache, repo) {
            bail!(
                "the worktree cache {} lies inside the {what} {}",
                self.cache.display(),
                repo.display()
            );
        }
        Ok(())
    }

    pub fn task_dir(&self, task: &str) -> PathBuf {
        self.root.join("tasks").join(task)
    }

    pub fn worktrees_of(&self, task: &str) -> PathBuf {
        self.cache.join("worktrees").join(task)
    }

    pub fn worktree(&self, task: &str, variant: &str) -> PathBuf {
        self.worktrees_of(task).join(variant)
    }

    pub fn staging_of(&self, task: &str) -> PathBuf {
        self.cache.join("staging").join(task)
    }

    pub fn staging(&self, task: &str, variant: &str, role: &str) -> PathBuf {
        self.cache
            .join("staging")
            .join(task)
            .join(variant)
            .join(role)
    }
}

fn cache_dir() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            let home =
                std::env::var_os("HOME").context("neither XDG_CACHE_HOME nor HOME is set")?;
            PathBuf::from(home).join(".cache")
        }
    };
    let dir = base.join("rsdd-eval");
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    canonical_dir(&dir, "worktree cache")
}
