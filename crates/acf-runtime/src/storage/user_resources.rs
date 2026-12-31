//! User-managed resource locations. Nothing in these directories is loaded implicitly.
use super::{Roots, io, normalize, overlaps, platform, user_home};
use acf_core::{Result, err};
use serde::Serialize;
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub struct UserResources {
    home: PathBuf,
    skills: PathBuf,
    mcp: PathBuf,
    extensions: PathBuf,
}

impl UserResources {
    pub fn locate() -> Option<Self> {
        let home = user_home()?;
        Some(Self {
            skills: home.join("skills"),
            mcp: home.join("mcp"),
            extensions: home.join("extensions"),
            home,
        })
    }

    fn checked_dirs(&self, dirs: &[&Path]) -> Result<(PathBuf, Vec<PathBuf>)> {
        let base = normalize(&self.home)?;
        let roots = Roots::resolve()?;
        let exe = env::current_exe().map_err(io)?;
        #[cfg(windows)]
        let exe = exe.canonicalize().map_err(io)?;
        let paths = dirs
            .iter()
            .map(|path| {
                let path = normalize(path)?;
                if overlaps(&roots.data, &path)
                    || overlaps(&roots.cache, &path)
                    || exe.parent().is_some_and(|bin| overlaps(bin, &path))
                {
                    return Err(err(
                        "invalid_root",
                        "Resource, data, cache and installation directories must be disjoint",
                    ));
                }
                Ok(path)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((base, paths))
    }

    pub fn init(&self) -> Result<()> {
        let (base, paths) = self.checked_dirs(&[&self.skills, &self.mcp, &self.extensions])?;
        for path in paths {
            platform::resource_dirs(&base, &path)?;
        }
        Ok(())
    }

    pub fn export_skill(&self, name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !files.iter().any(|(path, _)| *path == "SKILL.md")
            || !files.iter().all(|(path, _)| skill_file(path))
        {
            return Err(err("invalid_input", "Invalid bundled skill name or file"));
        }
        let (base, paths) = self.checked_dirs(&[&self.skills])?;
        let skills = &paths[0];
        let target = skills.join(name);
        let collision = || {
            err(
                "name_conflict",
                "A user skill with this name already exists",
            )
        };
        match fs::symlink_metadata(&target) {
            Ok(_) => return Err(collision()),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(io(e)),
        }

        let dirs = platform::resource_dirs(&base, skills)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(".acf-skill-");
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let staging = builder.tempdir_in(skills).map_err(io)?;
        for (relative, text) in files {
            let file = staging.path().join(relative);
            fs::create_dir_all(file.parent().unwrap()).map_err(io)?;
            let mut out = fs::File::create_new(file).map_err(io)?;
            out.write_all(text.as_bytes()).map_err(io)?;
            out.sync_all().map_err(io)?;
        }
        platform::publish_resource(
            dirs.last().unwrap(),
            staging.path().file_name().unwrap(),
            name,
        )
        .map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                collision()
            } else {
                io(e)
            }
        })?;
        let _ = staging.keep();
        Ok(target)
    }
}

fn skill_file(path: &str) -> bool {
    path == "SKILL.md"
        || path.split_once('/').is_some_and(|(folder, file)| {
            matches!(folder, "references" | "templates")
                && file.strip_suffix(".md").is_some_and(|stem| {
                    !stem.is_empty()
                        && stem
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                })
        })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn private_user_directories_support_create_only_export() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join(".acf");
        let user = UserResources {
            skills: home.join("skills"),
            mcp: home.join("mcp"),
            extensions: home.join("extensions"),
            home,
        };
        user.init().unwrap();
        user.init().unwrap();
        let files = [("SKILL.md", "skill"), ("references/guide.md", "guide")];
        let target = user.export_skill("test-skill", &files).unwrap();
        for (file, text) in files {
            assert_eq!(fs::read_to_string(target.join(file)).unwrap(), text);
        }
        assert_eq!(
            user.export_skill("test-skill", &files).unwrap_err().code,
            "name_conflict"
        );
        assert_eq!(fs::read_dir(&user.skills).unwrap().count(), 1);
    }
}
