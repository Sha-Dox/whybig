use std::path::Path;

/// Moves one file or folder to the Trash. The checks repeat what the interface
/// already does, because the disk may have changed since the scan.
pub fn to_trash(path: &Path) -> Result<(), String> {
    let meta = path.symlink_metadata().map_err(|_| "It's already gone. Scan again to update the sizes.")?;
    let parent = path.parent().ok_or("The whole disk can't be moved to the Trash.")?;
    let real = parent.canonicalize().map_err(|e| e.to_string())?;
    if meta.is_symlink() || real != parent {
        return Err("Something was replaced with a link since the scan, so nothing was moved.".into());
    }

    #[allow(unused_mut)]
    let mut trash = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        // The default asks Finder to do it, which needs an extra permission.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        trash.set_delete_method(DeleteMethod::NsFileManager);
    }
    trash.delete(path).map_err(|e| match e {
        trash::Error::Unknown { description } | trash::Error::Os { description, .. } => description,
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn refuses_links() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("whybig-rm-{}", std::process::id()));
        fs::create_dir_all(dir.join("real/inner")).unwrap();
        symlink(dir.join("real"), dir.join("link")).unwrap();
        assert!(to_trash(&dir.join("link")).is_err());
        assert!(to_trash(&dir.join("link/inner")).is_err());
        assert!(to_trash(&dir.join("missing")).is_err());
        assert!(dir.join("real/inner").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
