use std::fs::File;
use std::io::{self, Write};

pub(crate) struct RecordingFile(pub(crate) File);

impl Write for RecordingFile {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn write_all(&mut self, buffer: &[u8]) -> io::Result<()> {
        self.0.write_all(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()?;
        self.0.sync_data()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn unsupported_file_sync_is_an_error_not_a_successful_checkpoint() {
        use super::*;

        let file = File::options().write(true).open("/dev/null").unwrap();
        assert!(RecordingFile(file).flush().is_err());
    }
}
