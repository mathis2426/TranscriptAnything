fn main() {
    // Declaring the app commands makes them subject to capabilities: each
    // window only gets the commands its capability file allows (the preview
    // overlay cannot inject keystrokes, for instance).
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "live_params",
            "dictation_inject",
            "dictation_event",
            "dictation_erase_last",
            "dictation_undo_erase",
            "dictation_settings",
            "set_dictation_settings",
            "dictation_shortcut",
            "set_dictation_shortcut",
            "dictation_preview",
            "live_status",
            "live_configure",
            "live_start",
            "live_stop",
            "live_models",
            "live_microphones",
            "live_set_mic",
            "live_set_correction",
            "lab_state",
            "lab_test_pc",
            "lab_choose_configuration",
            "models_overview",
            "models_download",
            "models_cancel",
            "models_verify",
            "models_delete",
            "library_list",
            "library_search",
            "library_get",
            "library_rename",
            "library_delete",
            "library_export",
            "library_settings",
            "set_library_settings",
        ]),
    ))
    .expect("failed to run tauri-build");
}
