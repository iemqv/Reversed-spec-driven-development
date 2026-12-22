use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent;
use crate::config::{Config, Layout};
use crate::util::{TOOL_VERSION, git, now, read_json, sha256_file, write_json};

pub const FREEZE_FILE: &str = "freeze.json";

const FROZEN_FILES: &[&str] = &[
    "skills/rsdd/SKILL.md",
    "skills/rsdd/agents/coder.md",
    "skills/rsdd/agents/reviewer.md",
    "skills/rsdd/agents/fixer.md",
    "eval/control-brief.md",
    "eval/normalizer-brief.md",
];

const PROMPTS_DIR: &str = "eval/prompts";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Freeze {
    pub schema: u32,
    pub created_at: String,
    pub tool_version: String,
    pub rsdd_repo: PathBuf,
    pub rsdd_commit: String,
    pub rsdd_dirty: Vec<String>,
    pub files: BTreeMap<String, String>,
    pub grill_skills: Option<GrillSkills>,
    pub model: String,
    pub effort: Option<String>,
    pub agent: FrozenAgent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrillSkills {
    pub path: PathBuf,
    pub commit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrozenAgent {
    pub name: String,
    pub version: String,
}

pub fn freeze(layout: &Layout, config: &Config) -> Result<Freeze> {
    let path = layout.root.join(FREEZE_FILE);
    if path.exists() {
        bail!("{} already exists; the setup is frozen", path.display());
    }
    let rsdd_repo = config.rsdd_repo()?;
    layout.refuse_root_inside(&rsdd_repo, "RSDD repository")?;
    let rsdd_commit = git(&rsdd_repo, &["rev-parse", "HEAD"])?;
    let names = frozen_names(&rsdd_repo)?;
    let mut files = BTreeMap::new();
    for name in &names {
        files.insert(name.clone(), sha256_file(&rsdd_repo.join(name))?);
    }
    let mut status_args = vec!["status", "--porcelain=v1", "--untracked-files=all", "--"];
    status_args.extend(names.iter().map(String::as_str));
    let rsdd_dirty = git(&rsdd_repo, &status_args)?
        .lines()
        .filter(|line| line.len() > 3)
        .map(|line| line[3..].to_string())
        .collect();
    let grill_skills = match &config.grill_skills {
        Some(dir) => {
            let dir = dir
                .canonicalize()
                .with_context(|| format!("grill_skills {} does not exist", dir.display()))?;
            let commit = git(&dir, &["rev-parse", "HEAD"])?;
            Some(GrillSkills { path: dir, commit })
        }
        None => None,
    };
    let adapter = agent::adapter(&config.agent, &config.agent_settings(&config.agent))?;
    let version = adapter.version()?;
    let frozen = Freeze {
        schema: 1,
        created_at: now(),
        tool_version: TOOL_VERSION.to_string(),
        rsdd_repo,
        rsdd_commit,
        rsdd_dirty,
        files,
        grill_skills,
        model: config.model.clone(),
        effort: config.effort.clone(),
        agent: FrozenAgent {
            name: adapter.name().to_string(),
            version,
        },
    };
    write_json(&path, &frozen)?;
    Ok(frozen)
}

pub fn load(layout: &Layout) -> Result<Freeze> {
    let path = layout.root.join(FREEZE_FILE);
    if !path.exists() {
        bail!(
            "{} does not exist; run `rsdd-eval freeze` first",
            path.display()
        );
    }
    read_json(&path)
}

impl Freeze {
    pub fn verify(&self) -> Result<()> {
        let names = frozen_names(&self.rsdd_repo)?;
        let current: Vec<&String> = names.iter().collect();
        let recorded: Vec<&String> = self.files.keys().collect();
        if current != recorded {
            bail!(
                "the frozen file set changed since freeze: recorded {:?}, now {:?}",
                recorded,
                current
            );
        }
        let mut changed = Vec::new();
        for (name, hash) in &self.files {
            if &sha256_file(&self.rsdd_repo.join(name))? != hash {
                changed.push(name.as_str());
            }
        }
        if !changed.is_empty() {
            bail!(
                "frozen files changed since freeze: {}; the evaluation must restart",
                changed.join(", ")
            );
        }
        Ok(())
    }

    pub fn read_frozen(&self, name: &str) -> Result<String> {
        if !self.files.contains_key(name) {
            bail!("{name} is not a frozen file");
        }
        let path = self.rsdd_repo.join(name);
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
    }
}

fn frozen_names(rsdd_repo: &Path) -> Result<Vec<String>> {
    let mut names: Vec<String> = FROZEN_FILES.iter().map(|s| s.to_string()).collect();
    for name in &names {
        if !rsdd_repo.join(name).is_file() {
            bail!("frozen file {} is missing", rsdd_repo.join(name).display());
        }
    }
    let prompts = rsdd_repo.join(PROMPTS_DIR);
    if prompts.is_dir() {
        let mut found = Vec::new();
        for entry in fs::read_dir(&prompts)? {
            let entry = entry?;
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.ends_with(".md") && entry.file_type()?.is_file() {
                found.push(format!("{PROMPTS_DIR}/{file_name}"));
            }
        }
        names.extend(found);
    }
    names.sort();
    Ok(names)
}
