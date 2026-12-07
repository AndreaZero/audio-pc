use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::{
    audio::{CaptureOptions, SavedTrack},
    encoder::Format,
};

const PAGE_SIZE: usize = 40;

pub struct Library {
    connection: Mutex<Connection>,
    default_folder: PathBuf,
}

#[derive(Serialize)]
pub struct Settings {
    pub folder: PathBuf,
    default_folder: PathBuf,
    output: Option<String>,
    microphone: Option<String>,
    mode: String,
    format: String,
}

#[derive(Serialize)]
pub struct Recording {
    id: i64,
    name: String,
    device: String,
    format: String,
    recorded_at: i64,
    duration_ms: i64,
}

#[derive(Serialize)]
pub struct History {
    items: Vec<Recording>,
    next: Option<i64>,
}

impl Library {
    pub fn open(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let standard_path = app.path().app_local_data_dir()?;
        // Keep the database with the profile when WebView2 uses a custom data directory.
        let data = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or(standard_path);
        std::fs::create_dir_all(&data)?;
        let default_folder = app
            .path()
            .download_dir()
            .or_else(|_| app.path().document_dir())?
            .join("Audio PC");
        let mut connection = Connection::open(data.join("audio-pc.sqlite3"))?;
        connection.busy_timeout(Duration::from_secs(3))?;
        let schema = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        schema.execute_batch(
            "CREATE TABLE IF NOT EXISTS preferences (
                id INTEGER PRIMARY KEY CHECK(id = 1),
                folder TEXT,
                output TEXT,
                format TEXT NOT NULL DEFAULT 'mp3'
             );
             INSERT OR IGNORE INTO preferences (id) VALUES (1);
             CREATE TABLE IF NOT EXISTS recordings (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                name TEXT NOT NULL,
                device TEXT NOT NULL,
                format TEXT NOT NULL,
                recorded_at INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL
             );",
        )?;
        let version: u32 = schema.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version == 0 {
            schema.execute_batch(
                "ALTER TABLE preferences ADD COLUMN microphone TEXT;
                 ALTER TABLE preferences ADD COLUMN mode TEXT NOT NULL DEFAULT 'system';
                 PRAGMA user_version = 1;",
            )?;
        }
        schema.commit()?;
        Ok(Self {
            connection: Mutex::new(connection),
            default_folder,
        })
    }

    pub fn settings(&self) -> Result<Settings, String> {
        self.connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT folder, output, format, microphone, mode FROM preferences WHERE id = 1",
                [],
                |row| {
                    let folder: Option<String> = row.get(0)?;
                    Ok(Settings {
                        folder: folder
                            .map(PathBuf::from)
                            .unwrap_or_else(|| self.default_folder.clone()),
                        default_folder: self.default_folder.clone(),
                        output: row.get(1)?,
                        format: row.get(2)?,
                        microphone: row.get(3)?,
                        mode: row.get(4)?,
                    })
                },
            )
            .map_err(database_error)
    }

    pub fn set_folder(&self, folder: Option<&Path>) -> Result<PathBuf, String> {
        let value = folder.map(path_text).transpose()?;
        self.connection
            .lock()
            .unwrap()
            .execute("UPDATE preferences SET folder = ?1 WHERE id = 1", [value])
            .map_err(database_error)?;
        Ok(folder.unwrap_or(&self.default_folder).to_path_buf())
    }

    pub fn set_capture_options(&self, options: &CaptureOptions) -> Result<(), String> {
        self.connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE preferences SET output = ?1, format = ?2, microphone = ?3, mode = ?4 WHERE id = 1",
                params![options.output, options.format.extension(), options.microphone, options.mode.as_str()],
            )
            .map_err(database_error)?;
        Ok(())
    }

    pub fn add_recordings(
        &self,
        tracks: &[SavedTrack],
        format: Format,
    ) -> Result<Vec<i64>, String> {
        let recorded_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let mut database = self.connection.lock().unwrap();
        let transaction = database.transaction().map_err(database_error)?;
        let mut ids = Vec::with_capacity(tracks.len());
        for track in tracks {
            let name = track.path.file_name().unwrap_or_default().to_string_lossy();
            transaction
                .execute(
                    "INSERT INTO recordings (path, name, device, format, recorded_at, duration_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        path_text(&track.path)?,
                        name,
                        track.device,
                        format.extension(),
                        recorded_at,
                        track.duration_ms as i64
                    ],
                )
                .map_err(database_error)?;
            ids.push(transaction.last_insert_rowid());
        }
        transaction.commit().map_err(database_error)?;
        Ok(ids)
    }

    pub fn history(&self, before: Option<i64>, search: &str) -> Result<History, String> {
        let database = self.connection.lock().unwrap();
        let mut query = database
            .prepare(
                "SELECT id, name, device, format, recorded_at, duration_ms FROM recordings
                 WHERE id < ?1 AND (instr(lower(name), lower(?2)) > 0 OR instr(lower(device), lower(?2)) > 0)
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(database_error)?;
        let mut items = query
            .query_map(
                params![
                    before.unwrap_or(i64::MAX),
                    search.trim(),
                    PAGE_SIZE as i64 + 1
                ],
                |row| {
                    Ok(Recording {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        device: row.get(2)?,
                        format: row.get(3)?,
                        recorded_at: row.get(4)?,
                        duration_ms: row.get(5)?,
                    })
                },
            )
            .map_err(database_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(database_error)?;
        let next = if items.len() > PAGE_SIZE {
            items.pop();
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(History { items, next })
    }

    pub fn recording_path(&self, id: i64) -> Result<PathBuf, String> {
        self.connection
            .lock()
            .unwrap()
            .query_row("SELECT path FROM recordings WHERE id = ?1", [id], |row| {
                row.get::<_, String>(0).map(PathBuf::from)
            })
            .optional()
            .map_err(database_error)?
            .ok_or_else(|| "Registrazione non trovata nella cronologia.".to_string())
    }

    pub fn remove(&self, id: i64) -> Result<(), String> {
        self.connection
            .lock()
            .unwrap()
            .execute("DELETE FROM recordings WHERE id = ?1", [id])
            .map_err(database_error)?;
        Ok(())
    }
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "Il percorso contiene caratteri non supportati.".to_string())
}

fn database_error(error: rusqlite::Error) -> String {
    format!("Impossibile accedere al database locale. {error}")
}
