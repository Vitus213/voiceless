use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use gpui::{App, PathPromptOptions};

use super::{operation_error, require_portal_runtime};

/// Open GPUI's native file picker. Call on the UI thread, then await the
/// owned result from a GPUI task. `None` means GPUI reported cancellation.
pub fn pick_files(
    cx: &App,
    multiple: bool,
) -> impl Future<Output = io::Result<Option<Vec<PathBuf>>>> + use<> {
    let prompt = require_portal_runtime("Open file").map(|()| {
        cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple,
            prompt: None,
        })
    });
    async move { selected_files(dialog_result("Open file", prompt?.await)?) }
}

/// Choose a destination and write the bytes off the UI thread. Returns the
/// selected path only after the write succeeds, or `None` on cancellation.
/// Call on the UI thread; the returned future does not borrow `cx` or the name.
pub fn save_file(
    cx: &App,
    suggested_name: &str,
    contents: Vec<u8>,
) -> impl Future<Output = io::Result<Option<PathBuf>>> + use<> {
    save_reader(cx, suggested_name, io::Cursor::new(contents))
}

pub fn save_reader<R: io::Read + Send + 'static>(
    cx: &App,
    suggested_name: &str,
    mut contents: R,
) -> impl Future<Output = io::Result<Option<PathBuf>>> + use<R> {
    let prompt = (|| {
        validate_suggested_name(suggested_name)?;
        require_portal_runtime("Save file")?;
        let directory = dirs::download_dir()
            .filter(|path| path.is_dir())
            .or_else(dirs::home_dir)
            .map_or_else(std::env::current_dir, Ok)?;
        Ok::<_, io::Error>(cx.prompt_for_new_path(&directory, Some(suggested_name)))
    })();
    let executor = cx.background_executor().clone();
    async move {
        let Some(path) = dialog_result("Save file", prompt?.await)? else {
            return Ok(None);
        };
        executor
            .spawn(async move {
                std::fs::File::create(&path)
                    .and_then(|mut file| io::copy(&mut contents, &mut file))
                    .map_err(|error| operation_error("Write export", error.kind(), error))?;
                Ok(Some(path))
            })
            .await
    }
}

fn dialog_result<T>(
    action: &str,
    result: std::result::Result<gpui::Result<Option<T>>, impl std::fmt::Display>,
) -> io::Result<Option<T>> {
    result
        .map_err(|error| operation_error(action, ErrorKind::BrokenPipe, error))?
        .map_err(|error| operation_error(action, ErrorKind::Other, error))
}

fn selected_files(paths: Option<Vec<PathBuf>>) -> io::Result<Option<Vec<PathBuf>>> {
    // The Linux picker filters non-local URIs out of its successful response.
    if paths.as_ref().is_some_and(Vec::is_empty) {
        return Err(operation_error(
            "Open file",
            ErrorKind::InvalidData,
            "the picker returned no local files",
        ));
    }
    Ok(paths)
}

fn validate_suggested_name(name: &str) -> io::Result<()> {
    if name.contains('\0') || Path::new(name).file_name() != Some(OsStr::new(name)) {
        return Err(operation_error(
            "Save file",
            ErrorKind::InvalidInput,
            "the suggested name must be a filename, not a path",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_dialog_is_not_a_backend_failure() {
        assert_eq!(
            dialog_result::<PathBuf>("Save file", Ok::<_, &str>(Ok(None))).unwrap(),
            None
        );
        let error =
            dialog_result::<PathBuf>("Save file", Err("dialog channel closed")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);

        let error = dialog_result::<PathBuf>(
            "Save file",
            Ok::<_, &str>(Err(io::Error::other("no file picker service").into())),
        )
        .unwrap_err();
        assert!(error.to_string().contains("no file picker service"));
    }

    #[test]
    fn choosing_files_preserves_selection_order_and_rejects_empty_success() {
        assert_eq!(selected_files(None).unwrap(), None);
        let paths = vec![PathBuf::from("second.wav"), PathBuf::from("first.wav")];
        assert_eq!(selected_files(Some(paths.clone())).unwrap(), Some(paths));
        assert_eq!(
            selected_files(Some(Vec::new())).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn export_suggestion_must_be_a_filename_not_a_path() {
        assert!(validate_suggested_name("会议 2026.json").is_ok());
        for name in [
            "",
            ".",
            "..",
            "/export.txt",
            "../export.txt",
            "folder/export.txt",
            "export.txt/",
            "bad\0name",
        ] {
            assert_eq!(
                validate_suggested_name(name).unwrap_err().kind(),
                ErrorKind::InvalidInput,
                "{name:?}"
            );
        }
    }
}
