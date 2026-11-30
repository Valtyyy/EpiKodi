use om_core::{InputAction, InputService};
use tauri::State;

/// The TV implementation of the shared `ApiClient.sendInput`; the phone reaches the
/// same service through `POST /api/v1/input`.
#[tauri::command]
pub fn send_input(action: InputAction, state: State<'_, InputService>) {
    state.send(action);
}
