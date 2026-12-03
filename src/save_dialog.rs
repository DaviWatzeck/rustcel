use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum Kind {
    Workbook,
    Csv,
    Text,
    Pdf,
}

impl Kind {
    fn extension(self) -> &'static str {
        match self {
            Self::Workbook => "xlsx",
            Self::Csv => "csv",
            Self::Text => "tsv",
            Self::Pdf => "pdf",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Workbook => "Salvar como",
            Self::Csv | Self::Text => "Exportar texto",
            Self::Pdf => "Exportar PDF",
        }
    }

    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Workbook => ("Planilha do Excel", &["xlsx"]),
            Self::Csv => ("CSV delimitado", &["csv"]),
            Self::Text => ("Texto delimitado por tabulação", &["tsv", "txt"]),
            Self::Pdf => ("Documento PDF", &["pdf"]),
        }
    }
}

pub(crate) fn select(name: &str, directory: Option<&Path>) -> Result<Option<PathBuf>, String> {
    select_file(name, directory, Kind::Workbook)
}

pub(crate) fn select_text(
    name: &str,
    directory: Option<&Path>,
    tab_delimited: bool,
) -> Result<Option<PathBuf>, String> {
    let kind = if tab_delimited { Kind::Text } else { Kind::Csv };
    let name = format!("{name}.{}", kind.extension());
    select_file(&name, directory, kind)
}

pub(crate) fn select_pdf(name: &str, directory: Option<&Path>) -> Result<Option<PathBuf>, String> {
    select_file(&format!("{name}.pdf"), directory, Kind::Pdf)
}

#[cfg(windows)]
fn select_file(
    name: &str,
    directory: Option<&Path>,
    kind: Kind,
) -> Result<Option<PathBuf>, String> {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
        ptr,
    };
    use windows_sys::Win32::UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetSaveFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
            OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
    };

    let mut file = vec![0_u16; 32_768];
    for (dest, unit) in file[..32_767].iter_mut().zip(name.encode_utf16()) {
        *dest = unit;
    }
    let (label, extensions) = kind.filter();
    let patterns = extensions
        .iter()
        .map(|extension| format!("*.{extension}"))
        .collect::<Vec<_>>()
        .join(";");
    let filter: Vec<_> = format!("{label} ({patterns})\0{patterns}\0\0")
        .encode_utf16()
        .collect();
    let title: Vec<_> = kind.title().encode_utf16().chain([0]).collect();
    let extension: Vec<_> = kind.extension().encode_utf16().chain([0]).collect();
    let directory = directory.map(|directory| {
        directory
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    });
    // The dialog borrows these UTF-16 buffers until GetSaveFileNameW returns.
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrInitialDir: directory.as_deref().map_or(ptr::null(), <[u16]>::as_ptr),
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_DONTADDTORECENT
            | OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_OVERWRITEPROMPT
            | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(format!(
                "O diálogo de gravação falhou. Código do Windows {error}."
            ))
        };
    }
    let length = file
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(file.len());
    Ok(Some(PathBuf::from(OsString::from_wide(&file[..length]))))
}

#[cfg(not(windows))]
fn select_file(
    name: &str,
    directory: Option<&Path>,
    kind: Kind,
) -> Result<Option<PathBuf>, String> {
    let (label, extensions) = kind.filter();
    let mut dialog = rfd::FileDialog::new()
        .set_title(kind.title())
        .add_filter(label, extensions)
        .set_file_name(name);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    Ok(dialog.save_file())
}
