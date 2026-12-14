//! The window owns dialogs. File and console work runs off the UI thread.
use super::Language;
use crate::platform::{pick_files, save_reader};
use gpui::{AppContext as _, Context};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

type Outcome<T> = Result<Option<T>, String>;

pub(crate) fn import<P: 'static, T: Send + 'static>(
    cx: &mut Context<P>,
    work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
    done: impl FnOnce(&mut P, Outcome<T>, &mut Context<P>) + 'static,
) {
    let picker = pick_files(cx, false);
    let executor = cx.background_executor().clone();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Some(paths)) => {
                executor
                    .spawn(async move { work(&paths[0]).map(Some) })
                    .await
            }
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let _ = this.update(cx, |page, cx| {
            done(page, result, cx);
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub(crate) fn export<P: 'static, N: AsRef<str> + Send + 'static, R: Read + Send + 'static>(
    cx: &mut Context<P>,
    prepare: impl FnOnce() -> Result<(N, R), String> + Send + 'static,
    done: impl FnOnce(&mut P, Outcome<PathBuf>, &mut Context<P>) + 'static,
) {
    let task = cx.background_spawn(async move { prepare() });
    cx.spawn(async move |this, cx| {
        let result = match task.await {
            Ok((name, reader)) => {
                let Ok(dialog) = this.update(cx, |_, cx| save_reader(cx, name.as_ref(), reader))
                else {
                    return;
                };
                dialog.await.map_err(|e| e.to_string())
            }
            Err(error) => Err(error),
        };
        let _ = this.update(cx, |page, cx| {
            done(page, result, cx);
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

pub(crate) fn read_local_file(
    path: &Path,
    limit: u64,
    too_large: &'static str,
    l: Language,
) -> io::Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other(
            l.text("请选择普通文件", "Select a regular file"),
        ));
    }
    if metadata.len() > limit {
        return Err(io::Error::other(too_large));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(too_large));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn save_returns_the_selected_path_cancel_or_error(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("result.txt");
        let page = cx.new(|_| Vec::new());
        let save = |cx: &mut TestAppContext| {
            page.update(cx, |_, cx| {
                export(
                    cx,
                    || Ok(("result.txt", io::Cursor::new("完整文本".as_bytes()))),
                    |outcomes, result, _| outcomes.push(result),
                )
            });
            cx.run_until_parked();
        };
        save(cx);
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert!(!target.exists());
        save(cx);
        cx.simulate_new_path_selection(|_| Some(target.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "完整文本");
        save(cx);
        cx.simulate_new_path_selection(|_| Some(temp.path().to_owned()));
        cx.run_until_parked();
        page.read_with(cx, |results, _| {
            assert_eq!(results[0], Ok(None));
            assert_eq!(results[1], Ok(Some(target)));
            assert!(results[2].as_ref().unwrap_err().contains("Write export"));
        });
    }

    #[test]
    fn reads_exact_limit_and_rejects_larger_or_non_regular_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dictionary.json");
        std::fs::write(&path, b"0123").unwrap();
        let read =
            |path: &Path, limit| read_local_file(path, limit, "too large", Language::English);
        assert_eq!(read(&path, 4).unwrap(), b"0123");
        assert_eq!(read(&path, 3).unwrap_err().to_string(), "too large");
        assert_eq!(
            read(dir.path(), 4).unwrap_err().to_string(),
            "Select a regular file"
        );
    }
}
