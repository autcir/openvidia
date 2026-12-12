use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;

pub const DEFAULT_FILE_MODE: u32 = 0o600;

pub fn atomic_write(path: &Path, content: &str, mode: u32) -> Result<(), ConfigError> {
    let parent = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    fs::create_dir_all(parent).map_err(|source| ConfigError::io(parent, source))?;

    let file_name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("file");
    let temporary = temporary_path(parent, file_name);

    let result = write_temporary_then_rename(&temporary, path, content, mode);

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }

    result
}

fn write_temporary_then_rename(
    temporary: &Path,
    destination: &Path,
    content: &str,
    // On Windows the file keeps the profile directory ACL: a Unix mode has no
    // equivalent there, so the parameter stays unused on that target.
    #[cfg_attr(not(unix), allow(unused_variables))]
    mode: u32,
) -> Result<(), ConfigError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)
        .map_err(|source| ConfigError::io(temporary, source))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|source| ConfigError::io(temporary, source))?;
    }

    file.write_all(content.as_bytes())
        .map_err(|source| ConfigError::io(temporary, source))?;
    file.flush()
        .map_err(|source| ConfigError::io(temporary, source))?;
    file.sync_all()
        .map_err(|source| ConfigError::io(temporary, source))?;
    drop(file);

    fs::rename(temporary, destination).map_err(|source| ConfigError::io(destination, source))?;

    #[cfg(unix)]
    if let Ok(directory) = fs::File::open(destination.parent().unwrap_or_else(|| Path::new("."))) {
        let _ = directory.sync_all();
    }

    Ok(())
}

fn temporary_path(directory: &Path, file_name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();

    let mut attempt = 0u32;
    loop {
        let candidate = directory.join(format!(
            ".{file_name}.{}{attempt}{nanos}.tmp",
            std::process::id()
        ));

        if !candidate.exists() {
            return candidate;
        }

        attempt += 1;
    }
}

pub fn create_backup(path: &Path) -> Result<Option<PathBuf>, ConfigError> {
    if !path.is_file() {
        return Ok(None);
    }

    let directory = path
        .parent()
        .filter(|value| !value.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory).map_err(|source| ConfigError::io(directory, source))?;

    let stem = path
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("file");
    let extension = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let timestamp = chrono_like_timestamp();
    let backup = directory.join(format!("{stem}_backup_{timestamp}{extension}"));

    fs::copy(path, &backup).map_err(|source| ConfigError::io(path, source))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&backup, fs::Permissions::from_mode(0o600));
    }

    cleanup_old_backups(path, directory, 5);
    Ok(Some(backup))
}

fn cleanup_old_backups(original: &Path, directory: &Path, keep: usize) {
    let stem = original
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("file");
    let extension = original
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let prefix = format!("{stem}_backup_");

    let mut backups = Vec::new();
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .unwrap_or_default();

            if path.is_file()
                && name.starts_with(&prefix)
                && name.ends_with(&extension)
                && let Ok(metadata) = path.metadata()
                && let Ok(modified) = metadata.modified()
            {
                backups.push((modified, path));
            }
        }
    }

    backups.sort_by_key(|backup| std::cmp::Reverse(backup.0));
    for (_, path) in backups.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

fn chrono_like_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = now.as_secs();
    let micros = now.subsec_micros();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days + 719_468);

    format!(
        "{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}_{micros:06}",
        hour = seconds_of_day / 3_600,
        minute = (seconds_of_day % 3_600) / 60,
        second = seconds_of_day % 60,
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_point = (5 * day_of_year + 2) / 153;
    let month = if month_point < 10 {
        month_point + 3
    } else {
        month_point - 9
    } as u32;
    let day = (day_of_year - (153 * month_point + 2) / 5 + 1) as u32;
    let year = if month <= 2 { year + 1 } else { year };

    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_file_and_replaces_content() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.json");

        atomic_write(&path, "first", 0o600).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first");

        atomic_write(&path, "second", 0o600).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
    }

    #[test]
    fn backup_is_created_for_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("keys.json");
        atomic_write(&path, "[]", 0o600).unwrap();

        let backup = create_backup(&path).unwrap().unwrap();
        assert!(backup.is_file());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "[]");
    }
}
