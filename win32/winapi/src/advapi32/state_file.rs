use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use super::Registry;

impl Registry {
    pub(super) fn load_state(&mut self, path: PathBuf) {
        match File::open(&path) {
            Ok(file) => match serde_json::from_reader(io::BufReader::new(file)) {
                Ok(keys) => self.keys = keys,
                Err(error) => {
                    log::error!("read registry state {}: {error}", path.display());
                    return;
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                log::error!("read registry state {}: {error}", path.display());
                return;
            }
        }
        self.state_path = Some(path);
    }

    pub(super) fn save_state(&self) {
        if let Some(path) = &self.state_path
            && let Err(error) = self.write_state(path)
        {
            log::error!("write registry state {}: {error}", path.display());
        }
    }

    fn write_state(&self, path: &Path) -> io::Result<()> {
        let mut name = path
            .file_name()
            .ok_or(io::Error::from(io::ErrorKind::InvalidInput))?
            .to_os_string();
        name.push(format!(".{}.tmp", std::process::id()));
        let temporary = path.with_file_name(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&temporary)?;
        let result = (|| {
            let mut writer = io::BufWriter::new(file);
            serde_json::to_writer(&mut writer, &self.keys)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            drop(writer);
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advapi32::Value;

    #[test]
    fn saves_and_replaces_the_seed_registry() {
        const KEY: &str = "HKEY_CURRENT_USER\\Software\\Example";
        let path =
            std::env::temp_dir().join(format!("theseus-registry-{}.json", std::process::id()));
        let mut registry = Registry::default();
        registry.load_state(path.clone());
        registry.set(KEY, "Name", Value::Sz("C:\\Games\\é\"".into()));
        registry.set(KEY, "Data", Value::Binary(vec![0, 27, 255]));
        registry.set(KEY, "Counter", Value::Dword(17));
        registry.write_state(&path).unwrap();

        let mut restarted = Registry::default();
        restarted.set(KEY, "Deleted", Value::Dword(1));
        restarted.load_state(path.clone());
        fs::remove_file(path).unwrap();
        assert!(
            matches!(restarted.get(KEY, "name"), Some(Value::Sz(name)) if name == "C:\\Games\\é\"")
        );
        assert!(
            matches!(restarted.get(KEY, "data"), Some(Value::Binary(data)) if data == &[0, 27, 255])
        );
        assert!(matches!(
            restarted.get(KEY, "counter"),
            Some(Value::Dword(17))
        ));
        assert!(restarted.get(KEY, "deleted").is_none());
    }
}
