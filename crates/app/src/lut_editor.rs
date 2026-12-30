//! Bounded, cancellable validation for the Blood LUT inspector.
use liucast_graph::{FilterKind, NodeKind};
use liucast_ui::LutEditorView;
use liucast_ui_core::{InspectorControl, UiCore};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
    thread::JoinHandle,
};

const MAX_CUBE_BYTES: u64 = 16 * 1024 * 1024;

struct Validation {
    node: u64,
    path: String,
    cancelled: bool,
    handle: JoinHandle<Result<(), String>>,
}

#[derive(Default)]
pub(super) struct LutEditor {
    pub(super) view: Option<LutEditorView>,
    validation: Option<Validation>,
}

impl LutEditor {
    pub(super) fn action(
        &mut self,
        core: &mut UiCore,
        state: &mut [u32; 8],
        action: u32,
    ) -> Result<bool, String> {
        if action == 22 {
            self.open(core)?;
            state[4] = 3;
            return Ok(true);
        }
        if self.view.is_none() {
            return Ok(false);
        }
        if action == 24 {
            self.close();
            state[4] = 0;
            return Ok(true);
        }
        if self.view.as_ref().is_some_and(|view| view.loading) && action != 96 {
            return Err("LUT: espera la validacion o cancela".into());
        }
        let node = self.view.as_ref().expect("open LUT editor").node;
        match action {
            96 => self.validate()?,
            97 => self.clear(core)?,
            98..=99 => {
                core.node_param_step(
                    node,
                    InspectorControl::LutIntensity,
                    if action == 98 { -5 } else { 5 },
                )
                .map_err(|error| error.to_string())?;
            }
            200 => {
                core.node_param_toggle(node, InspectorControl::LutTetra)
                    .map_err(|error| error.to_string())?;
            }
            201 => return Err("LUT: comparacion A/B no implementada en el pipeline".into()),
            202..=204 => {
                core.node_param_cycle(
                    node,
                    match action {
                        202 => InspectorControl::LutOrder,
                        203 => InspectorControl::LutSpaceIn,
                        _ => InspectorControl::LutSpaceOut,
                    },
                )
                .map_err(|error| error.to_string())?;
            }
            _ => return Err("LUT: cierra el editor antes de cambiar otros controles".into()),
        }
        Ok(true)
    }

    pub(super) fn open(&mut self, core: &UiCore) -> Result<(), String> {
        let snapshot = core.snapshot();
        let inspector = snapshot.node_inspector.ok_or("selecciona un nodo LUT")?;
        if inspector.kind != NodeKind::Filter(FilterKind::Lut) {
            return Err("selecciona un nodo LUT".into());
        }
        self.close();
        self.view = Some(LutEditorView {
            node: inspector.node,
            path: inspector.params.lut_file,
            error: None,
            loading: false,
        });
        Ok(())
    }

    pub(super) fn close(&mut self) {
        self.view = None;
        if let Some(validation) = &mut self.validation {
            validation.cancelled = true;
        }
    }

    pub(super) fn character(&mut self, ch: char) -> Result<(), String> {
        let view = self.view.as_mut().ok_or("editor LUT cerrado")?;
        if view.loading {
            return Err("LUT: espera la validacion o cancela".into());
        }
        if ch.is_control() {
            return Err("LUT: caracter de control no permitido".into());
        }
        if view.path.chars().count() >= 512 {
            return Err("LUT: ruta limitada a 512 caracteres".into());
        }
        view.path.push(ch);
        view.error = None;
        Ok(())
    }

    pub(super) fn backspace(&mut self) -> Result<(), String> {
        let view = self.view.as_mut().ok_or("editor LUT cerrado")?;
        if view.loading {
            return Err("LUT: espera la validacion o cancela".into());
        }
        view.path.pop();
        view.error = None;
        Ok(())
    }

    pub(super) fn clear(&mut self, core: &mut UiCore) -> Result<(), String> {
        let view = self.view.as_mut().ok_or("editor LUT cerrado")?;
        if view.loading {
            return Err("LUT: espera la validacion o cancela".into());
        }
        core.set_lut_file(view.node, "")
            .map_err(|error| error.to_string())?;
        view.path.clear();
        view.error = None;
        Ok(())
    }

    pub(super) fn validate(&mut self) -> Result<(), String> {
        if self.validation.is_some() {
            return Err("LUT: ya existe una validacion pendiente".into());
        }
        let view = self.view.as_mut().ok_or("editor LUT cerrado")?;
        if view.path.trim().is_empty() {
            return Err("LUT: introduce un archivo .cube o pulsa QUITAR".into());
        }
        let path = view.path.clone();
        let worker_path = path.clone();
        let handle = std::thread::Builder::new()
            .name("liucast-lut-validate".into())
            .spawn(move || validate_cube(Path::new(&worker_path)))
            .map_err(|error| format!("LUT: no se pudo iniciar validacion: {error}"))?;
        self.validation = Some(Validation {
            node: view.node,
            path,
            cancelled: false,
            handle,
        });
        view.loading = true;
        view.error = None;
        Ok(())
    }

    pub(super) fn report(&mut self, core: &mut UiCore, error: String) {
        if let Some(view) = &mut self.view {
            view.error = Some(error.clone());
        }
        core.set_status(error);
    }

    pub(super) fn poll(&mut self, core: &mut UiCore) -> bool {
        if !self
            .validation
            .as_ref()
            .is_some_and(|job| job.handle.is_finished())
        {
            return false;
        }
        let job = self.validation.take().expect("finished validation exists");
        let result = job
            .handle
            .join()
            .unwrap_or_else(|_| Err("LUT: el worker de validacion fallo".into()));
        if job.cancelled {
            return true;
        }
        let Some(view) = &mut self.view else {
            return true;
        };
        if view.node != job.node || view.path != job.path {
            return true;
        }
        view.loading = false;
        let result = result.and_then(|()| {
            core.set_lut_file(job.node, &job.path)
                .map_err(|error| error.to_string())
        });
        if let Err(error) = result {
            self.report(core, error);
        }
        true
    }
}

fn validate_cube(path: &Path) -> Result<(), String> {
    if path.components().any(|part| matches!(part, Component::Normal(name) if name.as_encoded_bytes().eq_ignore_ascii_case(b".ok"))) {
        return Err("LUT: directorio protegido no permitido".into());
    }
    if !path
        .extension()
        .is_some_and(|extension| extension.as_encoded_bytes().eq_ignore_ascii_case(b"cube"))
    {
        return Err("LUT: solo se admiten archivos .cube".into());
    }
    let mut prefix = std::path::PathBuf::new();
    for component in path.components() {
        prefix.push(component.as_os_str());
        let metadata = fs::symlink_metadata(&prefix)
            .map_err(|error| format!("LUT: no se puede acceder al archivo: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err("LUT: enlaces simbolicos no admitidos".into());
        }
    }
    let metadata = fs::metadata(path)
        .map_err(|error| format!("LUT: no se puede acceder al archivo: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_CUBE_BYTES {
        return Err("LUT: debe ser un archivo regular de hasta 16 MiB".into());
    }
    let file = fs::File::open(path).map_err(|error| format!("LUT: no se pudo abrir: {error}"))?;
    let mut text = String::new();
    file.take(MAX_CUBE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("LUT: lectura UTF-8 fallida: {error}"))?;
    if text.len() as u64 > MAX_CUBE_BYTES {
        return Err("LUT: archivo supera 16 MiB".into());
    }
    liucast_video::parse_cube(&text).map_err(|error| format!("LUT: .cube invalido: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use liucast_ui_core::UiCoreEvent;
    use std::time::{Duration, Instant};

    fn core_with_lut() -> (UiCore, u64) {
        let mut core = UiCore::default();
        core.apply(UiCoreEvent::PaletteAdd(NodeKind::Filter(FilterKind::Lut)))
            .unwrap();
        let node = core.snapshot().selected_node.unwrap();
        (core, node)
    }

    fn fixture() -> std::path::PathBuf {
        let path = crate::temporary_output().with_extension("grado espacio.CUBE");
        fs::write(
            &path,
            "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
        )
        .unwrap();
        path
    }

    fn finish(editor: &mut LutEditor, core: &mut UiCore) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while editor.validation.is_some() {
            assert!(Instant::now() < deadline, "LUT validation must terminate");
            editor.poll(core);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn valid_file_commits_once_to_preview_and_preserves_program_and_history() {
        let (mut core, node) = core_with_lut();
        let path = fixture();
        let mut editor = LutEditor::default();
        editor.open(&core).unwrap();
        let original = core.snapshot().graph;
        let program = core.snapshot().workspace.program_graph;
        for ch in path.to_str().unwrap().chars() {
            editor.character(ch).unwrap();
        }
        assert_eq!(
            core.snapshot().graph,
            original,
            "typing must not restart capture by editing parameters"
        );
        editor.validate().unwrap();
        assert!(editor.validate().is_err(), "at most one worker");
        assert!(editor.character('x').is_err());
        finish(&mut editor, &mut core);
        assert!(editor.view.as_ref().unwrap().error.is_none());
        assert_eq!(
            core.snapshot().graph.node(node).unwrap().param("lut_file"),
            path.to_str()
        );
        assert_eq!(core.snapshot().workspace.program_graph, program);
        #[cfg(target_os = "linux")]
        {
            let flags = crate::recording_filter_arguments(&core.snapshot().graph);
            assert!(flags
                .windows(2)
                .any(|pair| pair[0] == "--lut" && pair[1] == path.to_str().unwrap()));
        }
        core.undo_graph();
        assert_eq!(core.snapshot().graph, original);
        core.redo_graph();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_file,
            path.to_str().unwrap()
        );
        assert_eq!(core.snapshot().workspace.program_graph, program);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn invalid_missing_and_protected_files_leave_graph_unchanged() {
        let (mut core, _) = core_with_lut();
        let path = fixture();
        fs::write(&path, "NOT_A_CUBE\n").unwrap();
        let original = core.snapshot().graph;
        let mut editor = LutEditor::default();
        for value in [
            path.clone(),
            crate::temporary_output().with_extension("missing.cube"),
            std::path::PathBuf::from(".ok/never-open.cube"),
            std::path::PathBuf::from("docs/capturas/never-open.bmp"),
        ] {
            editor.open(&core).unwrap();
            for ch in value.to_str().unwrap().chars() {
                editor.character(ch).unwrap();
            }
            editor.validate().unwrap();
            finish(&mut editor, &mut core);
            assert!(editor.view.as_ref().unwrap().error.is_some());
            assert_eq!(core.snapshot().graph, original);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancellation_and_deleted_nodes_do_not_accept_stale_results() {
        let (mut core, node) = core_with_lut();
        let path = fixture();
        let original = core.snapshot().graph;
        let mut editor = LutEditor::default();
        editor.open(&core).unwrap();
        editor.view.as_mut().unwrap().path = path.to_str().unwrap().into();
        editor.validate().unwrap();
        editor.close();
        editor.open(&core).unwrap();
        editor.view.as_mut().unwrap().path = path.to_str().unwrap().into();
        assert!(editor.validate().is_err());
        finish(&mut editor, &mut core);
        assert_eq!(core.snapshot().graph, original);
        editor.validate().unwrap();
        core.apply(UiCoreEvent::DeleteSelectedNodes).unwrap();
        assert!(core.snapshot().graph.node(node).is_none());
        finish(&mut editor, &mut core);
        assert!(editor.view.as_ref().unwrap().error.is_some());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn rejects_oversized_files_and_symlinks_and_edits_utf8_as_whole_characters() {
        let path = fixture();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_CUBE_BYTES + 1)
            .unwrap();
        assert!(validate_cube(&path).unwrap_err().contains("16 MiB"));
        let (core, _) = core_with_lut();
        let mut editor = LutEditor::default();
        editor.open(&core).unwrap();
        editor.character('é').unwrap();
        editor.backspace().unwrap();
        assert!(editor.view.as_ref().unwrap().path.is_empty());
        assert!(editor.character('\0').is_err());
        for _ in 0..512 {
            editor.character('a').unwrap();
        }
        assert!(editor.character('b').is_err());
        #[cfg(unix)]
        {
            let link = crate::temporary_output().with_extension("link.cube");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(validate_cube(&link).unwrap_err().contains("simbolicos"));
            fs::remove_file(link).unwrap();
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn clear_and_settings_use_real_node_parameters_without_touching_program() {
        let (mut core, node) = core_with_lut();
        core.set_lut_file(node, "saved.cube").unwrap();
        let program = core.snapshot().workspace.program_graph;
        let mut editor = LutEditor::default();
        let mut state = [0; 8];
        editor.action(&mut core, &mut state, 22).unwrap();
        assert_eq!(state[4], 3);
        editor.action(&mut core, &mut state, 98).unwrap();
        assert_eq!(
            core.snapshot().node_inspector.unwrap().params.lut_intensity,
            95
        );
        editor.action(&mut core, &mut state, 200).unwrap();
        assert!(
            !core
                .snapshot()
                .node_inspector
                .unwrap()
                .params
                .lut_tetrahedral
        );
        assert!(editor.action(&mut core, &mut state, 201).is_err());
        editor.action(&mut core, &mut state, 97).unwrap();
        assert!(editor.view.as_ref().unwrap().path.is_empty());
        assert_eq!(
            core.snapshot().graph.node(node).unwrap().param("lut_file"),
            Some("")
        );
        assert_eq!(core.snapshot().workspace.program_graph, program);
        editor.action(&mut core, &mut state, 24).unwrap();
        assert!(editor.view.is_none());
        assert_eq!(state[4], 0);
    }
}
