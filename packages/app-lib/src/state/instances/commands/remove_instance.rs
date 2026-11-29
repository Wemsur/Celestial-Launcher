use crate::ErrorKind;
use crate::state::{State, libraries};
use crate::state::instances::adapters::sqlite::instance_rows;
use crate::util::io;
use anyhow::bail;

pub(crate) async fn remove_instance(
	instance_id: &str,
	state: &State,
) -> crate::Result<()> {
	let _synced_options_lock = state.synced_options.lock().await;
	let _content_lock = state.instance_locks.lock_content(instance_id).await;
	let _store_lock = state.content_store.files_lock.lock().await;
	let _store_lease = state.content_store.lease().await;
	if crate::state::instance_has_running_process(instance_id, state).await? {
		bail!(ErrorKind::InputError("stop this instance before removing it".to_string()));
	}
	let sqlite_instance = instance_rows::get_instance_by_id(instance_id, &state.pool).await?;
	let instance = match sqlite_instance.as_ref() {
		Some(instance) => instance.clone(),
		None => libraries::list_instances_from_json(state).await?
			.into_iter().find(|instance| instance.id == instance_id)
			.ok_or_else(|| ErrorKind::InputError("Unknown instance".to_string()))?,
	};
	if sqlite_instance.is_some() {
		state.content_store.recover(Some(instance_id)).await?;
	}
	crate::api::instance::remove_generated_instance_files(instance_id, state).await?;
	if sqlite_instance.is_some() {
		instance_rows::delete_instance_by_id(instance_id, &state.pool).await?;
	}
	super::super::watcher::unwatch_instance_folder(
		&instance.id, &instance.path, &state.file_watcher, &state.directories,
	).await;
	let path = libraries::resolve_instance_dir(state, &instance.path);
	if path.exists() {
		io::remove_dir_all(&path).await?;
	}
	state.instance_locks.remove(instance_id);
	libraries::invalidate_instance_list_cache();
	Ok(())
}
