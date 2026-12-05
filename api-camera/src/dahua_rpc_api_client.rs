use anyhow::{Context, Result, anyhow, bail};
use app_core::domain::camera::{
    RawRecordingDownload, Recording, RecordingSegment, RecordingSummary,
};
use app_core::traits::api_camera_client::ApiCameraClient;
use async_trait::async_trait;
use chrono::{DateTime, Duration, FixedOffset, Local, NaiveDateTime, TimeZone, Utc};
use reqwest::Client;
use serde_json::{Value, json};
use std::path::Path;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::{ffmpeg_trim_and_convert, get_clip_interval, get_clip_interval_clamped};
const REQUEST_TIMEOUT_SECS: u64 = 15;
const DOWNLOAD_TIMEOUT_SECS: u64 = 300;
const DEFAULT_DAHUA_SD_DIR: &str = "/mnt/sd";

// Implementation for Dahua RPC2 (JSON-RPC over HTTP). Tested with IPC-HFW2320R-ZS (firmware 2016)

pub struct DahuaRpcApiCameraClient {
    host: String,
    user: String,
    password: String,
}

fn normalize_host_for_dahua(host: &str) -> String {
    host.trim_start_matches("http://")
        .trim_start_matches("https://")
        .to_string()
}

impl DahuaRpcApiCameraClient {
    pub fn new(host: String, user: String, password: String) -> Self {
        let normalized_host = normalize_host_for_dahua(&host);
        tracing::info!(
            "created new DahuaRpcApiCameraClient in host: {} and username: {}",
            normalized_host,
            user
        );

        Self {
            host: normalized_host,
            user,
            password,
        }
    }

    async fn connect_and_login(&self) -> anyhow::Result<DahuaClient> {
        let mut client = DahuaClient::new(&self.host, &self.user, &self.password)?;
        client.login().await?;
        Ok(client)
    }
}

#[async_trait]
impl ApiCameraClient for DahuaRpcApiCameraClient {
    async fn init(&mut self, host: Option<String>, user: Option<String>, password: Option<String>) {
        self.host = host.unwrap_or_else(|| self.host.clone());
        self.user = user.unwrap_or_else(|| self.user.clone());
        self.password = password.unwrap_or_else(|| self.password.clone());
    }

    async fn get_recordings(
        &self,
        time: DateTime<Utc>,
        clip_time: chrono::Duration,
    ) -> anyhow::Result<Vec<Recording>> {
        let mut recordings = Vec::new();

        let (start_time, end_time) = get_clip_interval(time, clip_time);

        let mut client = self.connect_and_login().await?;

        let result = client
            .find_recordings(0, start_time.into(), end_time.into())
            .await;

        client.logout().await.ok();

        match result {
            Ok(files) => files.iter().for_each(|file| {
                recordings.push(Recording {
                    name: file.file_path.clone(),
                    size_mb: file.length_bytes as f64 / 1024.0 / 1024.0,
                    begin: file.start_time.clone(),
                    end: file.end_time.clone(),
                })
            }),
            Err(e) => anyhow::bail!("Error listing files: {}", e),
        }

        Ok(recordings)
    }

    async fn get_recordings_range(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> anyhow::Result<Vec<RecordingSegment>> {
        if start >= end {
            return Ok(Vec::new());
        }

        let mut client = self.connect_and_login().await?;
        let result = client
            .find_recordings(0, start.into(), end.into())
            .await;
        client.logout().await.ok();

        let files = result.map_err(|e| anyhow!("Error listing files: {e}"))?;
        Ok(normalize_dahua_recordings_with_tz(&files, &Local, start, end))
    }

    async fn get_recording_summary(
        &self,
        start_time: Option<DateTime<Utc>>,
        end_time: Option<DateTime<Utc>>,
    ) -> anyhow::Result<RecordingSummary> {
        let end = end_time.unwrap_or_else(Utc::now);
        let start = start_time.unwrap_or_else(|| end - Duration::days(30));

        let mut client = self.connect_and_login().await?;
        let result = client
            .find_recordings(0, DateTime::from(start), DateTime::from(end))
            .await;
        client.logout().await.ok();

        let recordings = result?;
        let total_files = recordings.len();
        let total_size_mb: f64 = recordings
            .iter()
            .map(|r| r.length_bytes as f64 / 1024.0 / 1024.0)
            .sum();
        let first_begin = recordings.first().map(|r| r.start_time.clone());
        let last_end = recordings.last().map(|r| r.end_time.clone());

        Ok(RecordingSummary {
            total_files,
            total_size_mb,
            first_begin,
            last_end,
        })
    }

    async fn get_recording_list(
        &self,
        time: DateTime<Utc>,
        clip_time: chrono::Duration,
    ) -> anyhow::Result<Vec<Recording>> {
        self.get_recordings(time, clip_time).await
    }

    async fn download_recording(
        &self,
        recordings: &[Recording],
        event_time: DateTime<Utc>,
        clip_time: Duration,
        target_name: String,
    ) -> anyhow::Result<String> {
        // TODO remove get_chosen_recording and try to download only desired time for files
        let recording = match get_chosen_recording(recordings, event_time) {
            Some(recording) => recording,
            None => bail!("No recordings found"),
        };

        let (offset_secs, duration_secs) = compute_clip_window(&recording, event_time, clip_time)?;

        let mut client = self.connect_and_login().await?;
        tracing::info!("download_recording -> connected to Dahua camera");

        let target_name_with_extension = format!("./{target_name}.dav");

        let result = client
            .download_recording(&recording.name, Path::new(&target_name_with_extension))
            .await;
        tracing::info!(
            "download_recording -> file {target_name_with_extension:?} downloaded from camera"
        );

        client.logout().await.ok();

        if let Err(err) = result {
            anyhow::bail!("Download failed: {:?}", err)
        }

        let output_file = format!("./{target_name}.mp4");

        if let Err(err) = ffmpeg_trim_and_convert(
            Path::new(&target_name_with_extension),
            Path::new(&output_file),
            None,
            offset_secs,
            duration_secs,
            None,
            true,
        )
        .await
        {
            tracing::error!("Error with ffmpeg or not installed: {:?}", err);
            Ok(target_name_with_extension)
        } else {
            tracing::info!(
                "file {output_file:?} succesfully codified with ffmpeg. deleting original file:{target_name_with_extension:?}"
            );
            tokio::fs::remove_file(&target_name_with_extension)
                .await
                .ok();
            Ok(output_file)
        }
    }

    async fn download_recording_segment_raw(
        &self,
        segment: &RecordingSegment,
        _window_start: DateTime<Utc>,
        _window_end: DateTime<Utc>,
        target_stem: &str,
    ) -> anyhow::Result<RawRecordingDownload> {
        let ext = Path::new(&segment.name)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| e.eq_ignore_ascii_case("dav") || e.eq_ignore_ascii_case("mp4"))
            .unwrap_or("dav")
            .to_ascii_lowercase();

        let final_path = format!("{target_stem}.{ext}");
        let tmp_path = format!("{final_path}.tmp");
        if let Some(parent) = Path::new(&final_path).parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut client = self.connect_and_login().await?;
        let download_result = client
            .download_recording(&segment.name, Path::new(&tmp_path))
            .await;
        client.logout().await.ok();

        if let Err(err) = download_result {
            tokio::fs::remove_file(&tmp_path).await.ok();
            return Err(err);
        }

        tokio::fs::rename(&tmp_path, &final_path).await?;
        Ok(RawRecordingDownload {
            file_path: final_path,
            covers_full_segment: true,
            input_format: None,
        })
    }

    async fn set_optical_zoom(&self, zoom: u8) -> anyhow::Result<()> {
        let mut client = self.connect_and_login().await?;
        tracing::info!("set_optical_zoom -> connected to Dahua camera");
        let result = client.set_optical_zoom(zoom).await;
        client.logout().await.ok();
        result
    }

    async fn reboot(&self) -> anyhow::Result<()> {
        let mut client = self.connect_and_login().await?;
        tracing::info!("reboot -> connected to Dahua camera");
        let result = client.reboot().await;
        client.logout().await.ok();
        result
    }
}

struct DahuaClient {
    http: Client,
    download_http: Client,
    base_url: String,
    username: String,
    password: String,
    session: Option<i64>,
    next_id: u32,
}

#[derive(Debug, Clone)]
pub struct DahuaRecording {
    pub file_path: String,
    pub start_time: String,
    pub end_time: String,
    pub length_bytes: i64,
    pub channel: i64,
    pub file_type: String,
}

impl DahuaClient {
    pub fn new(host: &str, username: &str, password: &str) -> Result<Self> {
        let http = Client::builder()
            .cookie_store(true)
            .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .context("Cannot build HTTP client")?;
        let download_http = Client::builder()
            .cookie_store(true)
            .timeout(std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
            .build()
            .context("Cannot get download HTTP client")?;

        Ok(Self {
            http,
            download_http,
            base_url: format!("http://{host}"),
            username: username.to_string(),
            password: password.to_string(),
            session: None,
            next_id: 1,
        })
    }

    pub async fn login(&mut self) -> Result<()> {
        let id1 = self.next_request_id();
        let step1 = json!({
            "method": "global.login",
            "params": {
                "userName": self.username,
                "password": "",
                "clientType": "Web3.0",
                "loginType": "Direct",
            },
            "id": id1,
        });

        let resp1: Value = self
            .http
            .post(format!("{}/RPC2_Login", self.base_url))
            .json(&step1)
            .send()
            .await
            .context("Network error trying to login (step1)")?
            .json()
            .await
            .context("Not JSON response trying to login (step1)")?;
        let session = resp1
            .get("session")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("Camera without session in step1: {resp1}"))?;
        let realm = resp1["params"]["realm"]
            .as_str()
            .ok_or_else(|| anyhow!("No realm in step 1 response: {resp1}"))?;
        let random = resp1["params"]["random"]
            .as_str()
            .ok_or_else(|| anyhow!("No random in step 1 response: {resp1}"))?;
        let pwd_md5 = format!(
            "{:X}",
            md5::compute(format!("{}:{}:{}", self.username, realm, self.password))
        );
        let authorization = format!(
            "{:X}",
            md5::compute(format!("{}:{}:{}", self.username, random, pwd_md5))
        );

        let id2 = self.next_request_id();
        let step2 = json!({
            "method": "global.login",
            "params": {
                "userName": self.username,
                "password": authorization,
                "clientType": "Web3.0",
                "loginType": "Direct",
                "authorityType": "Default",
            },
            "id": id2,
            "session": session,
        });

        let resp2: Value = self
            .http
            .post(format!("{}/RPC2_Login", self.base_url))
            .json(&step2)
            .send()
            .await
            .context("Network error trying to login (step2)")?
            .json()
            .await
            .context("Not JSON response trying to login (step2)")?;

        if resp2.get("result") != Some(&Value::Bool(true)) {
            bail!("Error login into camera: {resp2}");
        }

        self.session = resp2
            .get("session")
            .and_then(Value::as_i64)
            .or(Some(session));
        Ok(())
    }

    pub async fn logout(&mut self) -> Result<()> {
        self.call("global.logout", json!(null)).await?;
        self.session = None;
        Ok(())
    }

    pub async fn find_recordings(
        &mut self,
        channel: i64,
        start: DateTime<Local>,
        end: DateTime<Local>,
    ) -> Result<Vec<DahuaRecording>> {
        let create = self
            .call("mediaFileFind.factory.create", json!(null))
            .await?;
        let object_id = create["result"]
            .as_i64()
            .ok_or_else(|| anyhow!("Cannot create recording finder: {create}"))?;
        let result = self
            .find_recordings_inner(object_id, channel, start, end)
            .await;

        if let Err(e) = self.destroy_finder(object_id).await {
            tracing::warn!("Cannot destroy finder {object_id}: {e:#}");
        }

        result
    }

    async fn find_recordings_inner(
        &mut self,
        object_id: i64,
        channel: i64,
        start: DateTime<Local>,
        end: DateTime<Local>,
    ) -> Result<Vec<DahuaRecording>> {
        // checked against Dahua IPC-HFW2320R-ZS and newer Dahua cameras
        let mut condition = json!({
            "Channel": channel,
            "Dirs": [DEFAULT_DAHUA_SD_DIR],
            "Types": ["dav", "mp4"],
            "Order": "Ascent",
            "Redundant": "Exclusion",
            "Events": null,
            "Flags": ["Timing", "Event", "Manual"],
            "StartTime": start.format("%Y-%m-%d %H:%M:%S").to_string(),
            "EndTime": end.format("%Y-%m-%d %H:%M:%S").to_string(),
        });

        let mut find_res = self
            .call_on_object(
                "mediaFileFind.findFile",
                json!({ "condition": condition.clone() }),
                Some(object_id),
            )
            .await;

        if find_res.is_err()
            || find_res
                .as_ref()
                .map(|f| f.get("result") != Some(&Value::Bool(true)))
                .unwrap_or(true)
        {
            // Fallback specifying /mnt/sd in case older firmware requires it
            condition["Dirs"] = json!([DEFAULT_DAHUA_SD_DIR]);
            condition["Types"] = json!(["dav"]);
            find_res = self
                .call_on_object(
                    "mediaFileFind.findFile",
                    json!({ "condition": condition }),
                    Some(object_id),
                )
                .await;
        }

        let find = find_res?;
        if find.get("result") != Some(&Value::Bool(true)) {
            bail!("error in findFile: {find}");
        }

        let mut recordings = Vec::new();
        loop {
            let next = self
                .call_on_object(
                    "mediaFileFind.findNextFile",
                    json!({ "count": 100 }),
                    Some(object_id),
                )
                .await?;

            let items = next["params"]["infos"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if items.is_empty() {
                break;
            }

            for item in &items {
                recordings.push(DahuaRecording {
                    file_path: item["FilePath"].as_str().unwrap_or_default().to_string(),
                    start_time: item["StartTime"].as_str().unwrap_or_default().to_string(),
                    end_time: item["EndTime"].as_str().unwrap_or_default().to_string(),
                    length_bytes: item["Length"].as_i64().unwrap_or_default(),
                    channel: item["Channel"].as_i64().unwrap_or(channel),
                    file_type: item["Type"].as_str().unwrap_or("dav").to_string(),
                });
            }
        }

        Ok(recordings)
    }

    pub async fn download_recording(
        &self,
        remote_file_path: &str,
        local_path: &Path,
    ) -> Result<()> {
        use diqwest::WithDigestAuth;
        use futures_util::StreamExt;

        let url = format!("{}/cgi-bin/RPC_Loadfile{}", self.base_url, remote_file_path);
        let response = self
            .download_http
            .get(&url)
            .send_digest_auth((self.username.as_str(), self.password.as_str()))
            .await
            .context("Error starting recording download")?;

        if !response.status().is_success() {
            bail!("Download failed (HTTP {}): {}", response.status(), url);
        }

        let mut file = File::create(local_path)
            .await
            .with_context(|| format!("Cannot create {}", local_path.display()))?;

        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("Error reading download stream")?;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;

        Ok(())
    }

    pub async fn set_optical_zoom(&mut self, zoom: u8) -> Result<()> {
        anyhow::ensure!(zoom <= 100, "zoom must be between 0 and 100");
        let zoom = f64::from(zoom) / 100.0;

        let inst = self
            .call("devVideoInput.factory.instance", json!({ "channel": 0 }))
            .await?;
        let object_id = inst["result"]
            .as_i64()
            .ok_or_else(|| anyhow!("Cannot get devVideoInput instance: {inst}"))?;

        let result = self
            .call_on_object(
                "devVideoInput.adjustFocus",
                json!({ "focus": 0.1724137931034483, "zoom": zoom }),
                Some(object_id),
            )
            .await;

        self.call_on_object("devVideoInput.destroy", json!(null), Some(object_id))
            .await
            .ok();

        result.map(|_| ())
    }

    pub async fn reboot(&mut self) -> Result<()> {
        let resp = self.call("magicBox.reboot", json!(null)).await?;
        tracing::info!("magicBox.reboot response: {resp}");
        Ok(())
    }

    fn next_request_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_on_object(method, params, None).await
    }

    async fn call_on_object(
        &mut self,
        method: &str,
        params: Value,
        object: Option<i64>,
    ) -> Result<Value> {
        let id = self.next_request_id();
        let mut body = json!({
            "method": method,
            "params": params,
            "id": id,
        });
        if let Some(session) = self.session {
            body["session"] = json!(session);
        }
        if let Some(obj) = object {
            body["object"] = json!(obj);
        }

        let resp: Value = self
            .http
            .post(format!("{}/RPC2", self.base_url))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("Network error calling {method}"))?
            .json()
            .await
            .with_context(|| format!("Not JSON response calling {method}"))?;

        if resp.get("result") == Some(&Value::Bool(false)) {
            bail!("camera refused {method}: {resp}");
        }
        Ok(resp)
    }

    async fn destroy_finder(&mut self, object_id: i64) -> Result<()> {
        self.call_on_object("mediaFileFind.close", json!(null), Some(object_id))
            .await
            .ok();
        self.call_on_object("mediaFileFind.destroy", json!(null), Some(object_id))
            .await?;
        Ok(())
    }
}

pub fn parse_dahua_time(
    time_string: &str,
    local_offset: FixedOffset,
) -> anyhow::Result<DateTime<Utc>> {
    parse_dahua_time_with_tz(time_string, &local_offset)
}

fn parse_dahua_time_with_tz<Tz: TimeZone>(
    time_string: &str,
    tz: &Tz,
) -> anyhow::Result<DateTime<Utc>> {
    let naive = NaiveDateTime::parse_from_str(time_string, "%Y-%m-%d %H:%M:%S")?;
    let local = tz
        .from_local_datetime(&naive)
        .earliest()
        .ok_or_else(|| anyhow::anyhow!("hora local ambigua o inválida: {time_string}"))?;
    Ok(local.with_timezone(&Utc))
}

fn normalize_dahua_recordings_with_tz<Tz: TimeZone>(
    files: &[DahuaRecording],
    tz: &Tz,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> Vec<RecordingSegment> {
    let mut segments: Vec<RecordingSegment> = files
        .iter()
        .filter_map(|file| {
            let begin = parse_dahua_time_with_tz(&file.start_time, tz).ok()?;
            let end = parse_dahua_time_with_tz(&file.end_time, tz).ok()?;
            if end <= begin {
                return None;
            }
            let size_mb = file.length_bytes.max(0) as f64 / 1024.0 / 1024.0;
            let seg = RecordingSegment::new(file.file_path.clone(), begin, end, size_mb);
            seg.intersects(range_start, range_end).then_some(seg)
        })
        .collect();
    segments.sort_by_key(|s| s.begin);
    segments
}

#[cfg(test)]
pub(crate) fn normalize_dahua_recordings(
    files: &[DahuaRecording],
    local_offset: FixedOffset,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> Vec<RecordingSegment> {
    normalize_dahua_recordings_with_tz(files, &local_offset, range_start, range_end)
}

pub fn get_chosen_recording(
    recordings: &[Recording],
    event_time: DateTime<Utc>,
) -> Option<Recording> {
    let local_offset = *event_time.with_timezone(&Local).offset();

    let parsed: Vec<(&Recording, DateTime<Utc>, DateTime<Utc>)> = recordings
        .iter()
        .filter_map(|r| {
            let begin = parse_dahua_time(&r.begin, local_offset).ok()?;
            let end = parse_dahua_time(&r.end, local_offset).ok()?;
            Some((r, begin, end))
        })
        .collect();

    // Prefer recordings where event_time matches the exact start time or falls inside [begin, end)
    parsed
        .iter()
        .find(|(_, begin, end)| *begin <= event_time && event_time < *end)
        .or_else(|| {
            parsed
                .iter()
                .find(|(_, begin, end)| *begin <= event_time && event_time <= *end)
        })
        .or_else(|| {
            parsed
                .iter()
                .min_by_key(|(_, start, _)| (*start - event_time).num_seconds().abs())
        })
        .map(|(r, _, _)| (*r).clone())
}

fn compute_clip_window(
    recording: &Recording,
    time: DateTime<Utc>,
    clip_time: Duration,
) -> anyhow::Result<(f64, f64)> {
    let (clamped_start, clamped_end) = get_clip_interval_clamped(time, clip_time);

    let local_offset = *time.with_timezone(&Local).offset();
    let recording_start = parse_dahua_time(&recording.begin, local_offset)
        .context("cannot parse recording begin time")?;
    let recording_end = parse_dahua_time(&recording.end, local_offset)
        .context("cannot parse recording end time")?;

    let desired_start = clamped_start;
    let desired_end = clamped_end;
    let desired_len = clamped_end - clamped_start;
    let file_len = recording_end - recording_start;

    let (window_start, window_end) = if file_len <= desired_len {
        (recording_start, recording_end)
    } else {
        let mut start = desired_start;
        let mut end = desired_end;

        if start < recording_start {
            let shift = recording_start - start;
            start = recording_start;
            end += shift;
        }
        if end > recording_end {
            let shift = end - recording_end;
            end = recording_end;
            start = (start - shift).max(recording_start);
        }

        (start, end)
    };

    if window_start >= window_end {
        anyhow::bail!(
            "invalid clip window: start={window_start} >= end={window_end} \
             (event time={time}, recording={recording_start}..{recording_end})"
        );
    }

    let offset_secs = (window_start - recording_start).num_milliseconds() as f64 / 1000.0;
    let duration_secs = (window_end - window_start).num_milliseconds() as f64 / 1000.0;

    tracing::info!(
        "download_recording -> time:{time:?} local_offset:{local_offset:?} recording:{recording_start:?}-{recording_end:?} window:{window_start:?}-{window_end:?} offset:{offset_secs:?} duration:{duration_secs:?}"
    );

    Ok((offset_secs, duration_secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn normalize_dahua_recordings_converts_local_to_utc_filters_and_sorts() {
        let offset = FixedOffset::east_opt(2 * 3600).unwrap();
        let range_start = Utc.with_ymd_and_hms(2026, 12, 4, 8, 0, 0).unwrap();
        let range_end = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();

        let files = vec![
            DahuaRecording {
                file_path: "/mnt/sd/later.dav".to_string(),
                start_time: "2026-12-04 12:30:00".to_string(), // 10:30Z
                end_time: "2026-12-04 13:00:00".to_string(),   // 11:00Z
                length_bytes: 2 * 1024 * 1024,
                channel: 0,
                file_type: "dav".to_string(),
            },
            DahuaRecording {
                file_path: "/mnt/sd/outside.dav".to_string(),
                start_time: "2026-12-04 09:00:00".to_string(), // 07:00Z
                end_time: "2026-12-04 10:00:00".to_string(),   // 08:00Z (non-overlapping [8:00, 12:00))
                length_bytes: 1024 * 1024,
                channel: 0,
                file_type: "dav".to_string(),
            },
            DahuaRecording {
                file_path: "/mnt/sd/earlier.dav".to_string(),
                start_time: "2026-12-04 09:55:00".to_string(), // 07:55Z (crosses start boundary)
                end_time: "2026-12-04 10:10:00".to_string(),   // 08:10Z
                length_bytes: 5 * 1024 * 1024,
                channel: 0,
                file_type: "dav".to_string(),
            },
        ];

        let segments = normalize_dahua_recordings(&files, offset, range_start, range_end);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].name, "/mnt/sd/earlier.dav");
        assert_eq!(
            segments[0].begin,
            Utc.with_ymd_and_hms(2026, 12, 4, 7, 55, 0).unwrap()
        );
        assert_eq!(
            segments[0].end,
            Utc.with_ymd_and_hms(2026, 12, 4, 8, 10, 0).unwrap()
        );
        assert_eq!(segments[0].duration_secs, 900);
        assert!((segments[0].size_mb - 5.0).abs() < 1e-6);

        assert_eq!(segments[1].name, "/mnt/sd/later.dav");
        assert_eq!(
            segments[1].begin,
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 30, 0).unwrap()
        );
        assert_eq!(segments[1].duration_secs, 1800);
    }

    #[tokio::test]
    async fn dahua_get_recordings_range_queries_rpc2_and_returns_utc_segments() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let mut find_next_count = 0u32;
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                let method = json["method"].as_str().unwrap_or("");

                let resp_json = match method {
                    "global.login" => {
                        if json["params"]["password"].as_str() == Some("") {
                            json!({
                                "result": false,
                                "session": 12345,
                                "params": { "realm": "Login to cam", "random": "999999" }
                            })
                        } else {
                            json!({ "result": true, "session": 12345 })
                        }
                    }
                    "mediaFileFind.factory.create" => json!({ "result": 7 }),
                    "mediaFileFind.findFile" => json!({ "result": true }),
                    "mediaFileFind.findNextFile" => {
                        find_next_count += 1;
                        if find_next_count == 1 {
                            let now_local = Local::now();
                            let b = (now_local - Duration::minutes(10))
                                .format("%Y-%m-%d %H:%M:%S")
                                .to_string();
                            let e = (now_local - Duration::minutes(5))
                                .format("%Y-%m-%d %H:%M:%S")
                                .to_string();
                            json!({
                                "result": true,
                                "params": {
                                    "infos": [{
                                        "FilePath": "/mnt/sd/2026-12-04/001.dav",
                                        "StartTime": b,
                                        "EndTime": e,
                                        "Length": 3145728,
                                        "Channel": 0,
                                        "Type": "dav"
                                    }]
                                }
                            })
                        } else {
                            json!({ "result": true, "params": { "infos": [] } })
                        }
                    }
                    "mediaFileFind.close" | "mediaFileFind.destroy" | "global.logout" => {
                        json!({ "result": true })
                    }
                    _ => json!({ "result": false }),
                };

                let resp_body = resp_json.to_string();
                let http_resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(http_resp.as_bytes()).await;
                if method == "global.logout" {
                    break;
                }
            }
        });

        let client = DahuaRpcApiCameraClient::new(
            addr.to_string(),
            "admin".to_string(),
            "pass".to_string(),
        );
        let end = Utc::now();
        let start = end - Duration::hours(1);
        let segments = client.get_recordings_range(start, end).await.unwrap();

        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].name, "/mnt/sd/2026-12-04/001.dav");
        assert_eq!(segments[0].duration_secs, 300);
        assert!((segments[0].size_mb - 3.0).abs() < 1e-6);

        let _ = server.await;
    }

    #[tokio::test]
    async fn dahua_download_recording_segment_raw_downloads_full_dav_and_marks_reusable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = b"DAHUA_RAW_DAV_BYTES";

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = req.lines().next().unwrap_or("");
                if first_line.starts_with("GET /cgi-bin/RPC_Loadfile") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(payload).await;
                    continue;
                }

                let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
                let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
                let method = json["method"].as_str().unwrap_or("");
                let resp_json = match method {
                    "global.login" => {
                        if json["params"]["password"].as_str() == Some("") {
                            json!({
                                "result": false,
                                "session": 12345,
                                "params": { "realm": "Login to cam", "random": "999999" }
                            })
                        } else {
                            json!({ "result": true, "session": 12345 })
                        }
                    }
                    "global.logout" => json!({ "result": true }),
                    _ => json!({ "result": true }),
                };
                let resp_body = resp_json.to_string();
                let http_resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(http_resp.as_bytes()).await;
            }
        });

        let client = DahuaRpcApiCameraClient::new(
            addr.to_string(),
            "admin".to_string(),
            "pass".to_string(),
        );
        let seg = RecordingSegment::new(
            "/mnt/sd/2026-12-04/001.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 0).unwrap(),
            3.0,
        );
        let tmp_dir = std::env::temp_dir().join(format!("oet_dahua_raw_{}", uuid::Uuid::new_v4()));
        let stem = tmp_dir.join("seg");
        let downloaded = client
            .download_recording_segment_raw(
                &seg,
                seg.begin,
                seg.begin + Duration::seconds(120),
                stem.to_str().unwrap(),
            )
            .await
            .unwrap();

        assert!(downloaded.covers_full_segment);
        assert!(downloaded.input_format.is_none());
        assert!(downloaded.file_path.ends_with(".dav"));
        assert_eq!(tokio::fs::read(&downloaded.file_path).await.unwrap(), payload);

        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        let _ = server.await;
    }
}
