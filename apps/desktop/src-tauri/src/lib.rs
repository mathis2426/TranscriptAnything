use ta_core::latency::LiveParams;
use tauri::Manager;

mod dictation;
mod engines;
mod gpu;
mod import;
mod lab;
pub mod library;
mod live;
mod llm;
mod meeting;
mod models;
mod notion;
mod overlay;
mod project;
mod summary;

/// Live parameters for a position of the latency slider (`0` = Instant,
/// `0.5` = Balanced, `1` = Accurate). The UI shows them next to the slider.
#[tauri::command]
fn live_params(slider: f32) -> LiveParams {
    LiveParams::from_slider(slider)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(models::ModelJobs::default())
        .setup(|app| {
            library::setup(app.handle());
            dictation::setup(app.handle())?;
            live::setup(app.handle());
            import::setup(app.handle());
            summary::setup(app.handle());
            project::setup(app.handle());
            notion::setup(app.handle());
            meeting::setup(app.handle());
            if gpu::BuildGpu::current().cuda
                && let Some(window) = app.get_webview_window("main")
            {
                // The GPU build installs next to the regular one: say which
                // one is running.
                let _ = window.set_title("Transcript Anything — version carte graphique (NVIDIA)");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            live_params,
            dictation::dictation_inject,
            dictation::dictation_event,
            dictation::dictation_erase_last,
            dictation::dictation_undo_erase,
            dictation::dictation_settings,
            dictation::set_dictation_settings,
            dictation::dictation_shortcut,
            dictation::set_dictation_shortcut,
            dictation::dictation_preview,
            live::live_status,
            live::live_configure,
            live::live_start,
            live::live_stop,
            live::live_models,
            live::live_microphones,
            live::live_set_mic,
            live::live_set_correction,
            lab::lab_state,
            lab::lab_test_pc,
            lab::lab_choose_configuration,
            models::models_overview,
            models::models_download,
            models::models_cancel,
            models::models_verify,
            models::models_delete,
            library::library_list,
            library::library_search,
            library::library_get,
            library::library_rename,
            library::library_delete,
            library::library_export,
            library::library_settings,
            library::set_library_settings,
            import::import_status,
            import::import_models,
            import::import_start,
            import::import_cancel,
            import::import_result,
            import::import_pick_file,
            summary::summary_availability,
            summary::library_summarize,
            summary::summary_status,
            summary::summary_cancel,
            project::projects_list,
            project::project_create,
            project::project_rename,
            project::project_delete,
            project::project_get,
            project::project_add,
            project::project_remove_source,
            project::project_retry_source,
            project::project_regenerate,
            project::project_queue_status,
            project::project_cancel,
            project::project_pick_files,
            project::course::project_set_level,
            project::course::project_set_checked,
            project::course::project_set_model,
            project::course::project_models,
            project::course::project_change_figure,
            project::course::project_remove_figure,
            project::course::project_frame,
            project::course::project_source_notes,
            project::course::project_export_markdown,
            notion::notion_status,
            notion::notion_connect,
            notion::notion_disconnect,
            notion::notion_search,
            notion::notion_set_parent,
            notion::notion_export_project,
            meeting::meeting_status,
            meeting::meeting_start,
            meeting::meeting_pause,
            meeting::meeting_resume,
            meeting::meeting_stop,
            meeting::meeting_cancel,
            meeting::meeting_retry,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    //! The front-end JSON files must be exactly what ta-core produces: every
    //! value is deserialised into its Rust type, serialised again and compared.

    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::Value;
    use ta_core::edit::{Edit, validate_edits};
    use ta_core::job::{JobEvent, JobRequest};
    use ta_core::lang::{Lang, LanguageProfile};
    use ta_core::latency::{LatencyPreset, LiveParams};
    use ta_core::transcript::{Segment, Transcript};

    use super::live_params;

    const FIXTURES: &str = include_str!("../../src/fixtures/core.json");
    const SCENARIO: &str = include_str!("../../src/scenarios/dictation-demo.json");

    /// JavaScript writes `1.0` as `1`: compare every number as an `f64`.
    fn normalize_numbers(value: &Value) -> Value {
        match value {
            Value::Number(n) => Value::from(n.as_f64().unwrap()),
            Value::Array(items) => Value::Array(items.iter().map(normalize_numbers).collect()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), normalize_numbers(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> T {
        let typed: T = serde_json::from_value(value.clone())
            .unwrap_or_else(|e| panic!("{value} does not match the Rust type: {e}"));
        // Through a string so that f32 values are printed the way Rust prints them.
        let back: Value = serde_json::from_str(&serde_json::to_string(&typed).unwrap()).unwrap();
        assert_eq!(
            normalize_numbers(&back),
            normalize_numbers(value),
            "JSON shape differs from what Rust produces"
        );
        typed
    }

    fn each<T: Serialize + DeserializeOwned>(fixtures: &Value, key: &str) -> Vec<T> {
        fixtures[key]
            .as_array()
            .unwrap_or_else(|| panic!("missing array {key}"))
            .iter()
            .map(round_trip)
            .collect()
    }

    fn check_segment(segment: &Segment) {
        validate_edits(&segment.words, &segment.edits, &[])
            .unwrap_or_else(|e| panic!("segment {} rev {}: {e}", segment.id, segment.rev));
        assert!(segment.stable_len <= segment.words.len());
    }

    #[test]
    fn fixtures_match_ta_core_json() {
        let f: Value = serde_json::from_str(FIXTURES).unwrap();
        each::<Edit>(&f, "edits");
        each::<LanguageProfile>(&f, "language_profiles");
        each::<Lang>(&f, "langs");
        each::<LatencyPreset>(&f, "latency_presets");
        each::<JobRequest>(&f, "job_requests");
        each::<JobEvent>(&f, "job_events");
        check_segment(&round_trip::<Segment>(&f["segment"]));
        round_trip::<Transcript>(&f["transcript"]);
    }

    #[test]
    fn live_params_fixtures_match_from_slider() {
        let f: Value = serde_json::from_str(FIXTURES).unwrap();
        for case in f["live_params_by_slider"].as_array().unwrap() {
            let slider = case["slider"].as_f64().unwrap() as f32;
            let params: LiveParams = round_trip(&case["params"]);
            assert_eq!(live_params(slider), params, "slider {slider}");
        }
    }

    #[test]
    fn demo_scenario_is_made_of_valid_job_events() {
        let s: Value = serde_json::from_str(SCENARIO).unwrap();
        let steps = s["steps"].as_array().unwrap();
        assert!(!steps.is_empty());
        for step in steps {
            if let JobEvent::SegmentUpdated { segment, .. } = round_trip(&step["event"]) {
                check_segment(&segment);
            }
        }
    }
}
