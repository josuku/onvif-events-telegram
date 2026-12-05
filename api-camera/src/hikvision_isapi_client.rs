use anyhow::{Context, Result, bail};
use app_core::domain::camera::{
    RawRecordingDownload, Recording, RecordingSegment, RecordingSummary,
};
use app_core::traits::api_camera_client::ApiCameraClient;
use async_trait::async_trait;
use chrono::{DateTime, Duration, FixedOffset, Local, Utc};
use futures_util::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use std::path::Path;
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::{ffmpeg_trim_and_convert, get_clip_interval, get_clip_interval_clamped};

const REQUEST_TIMEOUT_SECS: u64 = 15;
const DOWNLOAD_TIMEOUT_SECS: u64 = 300;
const DEFAULT_TRACK_ID: u32 = 101;
const ISAPI_SEARCH_PAGE_SIZE: u32 = 40;
const MAX_SEARCH_PAGES: u32 = 100; // Safeguard limit to avoid infinite loops

pub struct HikvisionIsapiApiCameraClient {
    host: String,
    user: String,
    password: String,
    http: Client,
    download_http: Client,
    local_time_labeled_as_utc: bool, // some cameras return recordings in their local time with Z
}

fn normalize_host(host: &str) -> String {
    host.trim_start_matches("http://")
        .trim_start_matches("https://")
        .to_string()
}

impl HikvisionIsapiApiCameraClient {
    pub fn new(
        host: String,
        user: String,
        password: String,
        local_time_labeled_as_utc: bool,
    ) -> Self {
        let normalized_host = normalize_host(&host);
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .expect("Cannot build HTTP client");
        let download_http = Client::builder()
            .timeout(std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
            .build()
            .expect("Cannot build download HTTP client");

        tracing::info!(
            "created new HikvisionIsapiCameraClient in host: {} and username: {} (fake utc: {})",
            normalized_host,
            user,
            local_time_labeled_as_utc
        );

        Self {
            host: normalized_host,
            user,
            password,
            http,
            download_http,
            local_time_labeled_as_utc,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.host)
    }

    async fn download_raw_to_path(&self, playback_uri: &str, dest_path: &Path) -> Result<()> {
        let download_body = build_download_body(playback_uri);
        let response = self
            .download_http
            .get(format!("{}/ISAPI/ContentMgmt/download", self.base_url()))
            .basic_auth(&self.user, Some(&self.password))
            .header("Content-Type", "application/xml")
            .body(download_body)
            .send()
            .await
            .context("Error starting ISAPI recording download")?;

        if !response.status().is_success() {
            bail!("ISAPI download failed (HTTP {})", response.status());
        }

        let mut file = File::create(dest_path)
            .await
            .with_context(|| format!("Cannot create {}", dest_path.display()))?;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("Error reading ISAPI download stream")?;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok(())
    }

    async fn search_all_matches(
        &self,
        query_start: DateTime<Utc>,
        query_end: DateTime<Utc>,
    ) -> Result<Vec<SearchMatchItem>> {
        self.search_all_matches_filtered(query_start, query_end, true)
            .await
    }

    async fn search_with_broad_fallback(
        &self,
        query_start: DateTime<Utc>,
        query_end: DateTime<Utc>,
    ) -> Result<Vec<SearchMatchItem>> {
        match self
            .search_all_matches_filtered(query_start, query_end, false)
            .await
        {
            Ok(items) if !items.is_empty() => Ok(items),
            Ok(empty) => {
                tracing::debug!(
                    "ISAPI broad search returned 0 items for {}; falling back to VideoMotion filter",
                    self.host
                );
                match self
                    .search_all_matches_filtered(query_start, query_end, true)
                    .await
                {
                    Ok(filtered) => Ok(filtered),
                    Err(err) => {
                        tracing::debug!(
                            "ISAPI VideoMotion fallback failed after empty broad search ({}); returning empty",
                            err
                        );
                        Ok(empty)
                    }
                }
            }
            Err(broad_err) => {
                tracing::warn!(
                    "ISAPI broad search failed for {} ({}); falling back to VideoMotion filter",
                    self.host,
                    broad_err
                );
                self.search_all_matches_filtered(query_start, query_end, true)
                    .await
            }
        }
    }

    async fn search_all_matches_filtered(
        &self,
        query_start: DateTime<Utc>,
        query_end: DateTime<Utc>,
        include_motion_filter: bool,
    ) -> Result<Vec<SearchMatchItem>> {
        let search_id = uuid::Uuid::new_v4().to_string();
        let mut position: u32 = 0;
        let mut all_items: Vec<SearchMatchItem> = Vec::new();

        for _ in 0..MAX_SEARCH_PAGES {
            let body = build_search_body_with_filter(
                DEFAULT_TRACK_ID,
                query_start,
                query_end,
                &search_id,
                position,
                ISAPI_SEARCH_PAGE_SIZE,
                include_motion_filter,
            );

            let resp = self
                .http
                .post(format!("{}/ISAPI/ContentMgmt/search", self.base_url()))
                .basic_auth(&self.user, Some(&self.password))
                .header("Content-Type", "application/xml")
                .body(body)
                .send()
                .await
                .context("Network error calling ISAPI search")?;

            if !resp.status().is_success() {
                bail!("ISAPI search failed (HTTP {})", resp.status());
            }

            let xml = resp
                .text()
                .await
                .context("Cannot read ISAPI search response body")?;

            let parsed: CmSearchResult =
                quick_xml::de::from_str(&xml).context("Cannot parse ISAPI search XML")?;

            let items_count = parsed.match_list.items.len();
            let is_more = parsed
                .response_status_strg
                .as_deref()
                .map(|s| s.eq_ignore_ascii_case("MORE"))
                .unwrap_or(false);

            all_items.extend(parsed.match_list.items);

            if !is_more || items_count == 0 {
                break;
            }

            position += items_count as u32;
        }

        Ok(all_items)
    }
}

#[async_trait]
impl ApiCameraClient for HikvisionIsapiApiCameraClient {
    async fn init(&mut self, host: Option<String>, user: Option<String>, password: Option<String>) {
        if let Some(h) = host {
            self.host = normalize_host(&h);
        }
        if let Some(u) = user {
            self.user = u;
        }
        if let Some(p) = password {
            self.password = p;
        }
    }

    async fn get_recordings(
        &self,
        time: DateTime<Utc>,
        clip_time: Duration,
    ) -> Result<Vec<Recording>> {
        let (start_time, end_time) = get_clip_interval(time, clip_time);

        let local_offset = self
            .local_time_labeled_as_utc
            .then(|| *time.with_timezone(&Local).offset());

        let (query_start, query_end) = match local_offset {
            Some(offset) => (
                fake_utc_with_offset(start_time, offset),
                fake_utc_with_offset(end_time, offset),
            ),
            None => (start_time, end_time),
        };

        let items = self.search_all_matches(query_start, query_end).await?;

        let recordings = items
            .into_iter()
            .map(|item| {
                let size_mb = extract_query_param(&item.descriptor.playback_uri, "size")
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|bytes| bytes / 1024.0 / 1024.0)
                    .unwrap_or(0.0);

                let (begin, end) = match local_offset {
                    Some(offset) => (
                        correct_fake_utc(&item.time_span.start_time, offset)
                            .unwrap_or_else(|_| item.time_span.start_time.clone()),
                        correct_fake_utc(&item.time_span.end_time, offset)
                            .unwrap_or_else(|_| item.time_span.end_time.clone()),
                    ),
                    None => (
                        item.time_span.start_time.clone(),
                        item.time_span.end_time.clone(),
                    ),
                };

                Recording {
                    name: item.descriptor.playback_uri,
                    size_mb,
                    begin,
                    end,
                }
            })
            .collect();

        Ok(recordings)
    }

    async fn get_recordings_range(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<Vec<RecordingSegment>> {
        if start >= end {
            return Ok(Vec::new());
        }

        let local_offset = self
            .local_time_labeled_as_utc
            .then(|| *start.with_timezone(&Local).offset());

        let (query_start, query_end) = if self.local_time_labeled_as_utc {
            let start_off = *start.with_timezone(&Local).offset();
            let end_off = *end.with_timezone(&Local).offset();
            (
                fake_utc_with_offset(start, start_off),
                fake_utc_with_offset(end, end_off),
            )
        } else {
            (start, end)
        };

        let items = self
            .search_with_broad_fallback(query_start, query_end)
            .await?;

        Ok(normalize_isapi_matches(items, local_offset, start, end))
    }

    async fn get_recording_summary(
        &self,
        start_time: Option<DateTime<Utc>>,
        end_time: Option<DateTime<Utc>>,
    ) -> Result<RecordingSummary> {
        let end = end_time.unwrap_or_else(Utc::now);
        let start = start_time.unwrap_or_else(|| end - Duration::days(30));

        let local_offset = self
            .local_time_labeled_as_utc
            .then(|| *end.with_timezone(&Local).offset());

        let (query_start, query_end) = match local_offset {
            Some(offset) => (
                fake_utc_with_offset(start, offset),
                fake_utc_with_offset(end, offset),
            ),
            None => (start, end),
        };

        let items = self.search_all_matches(query_start, query_end).await?;

        let total_files = items.len();
        let total_size_mb: f64 = items
            .iter()
            .map(|item| {
                extract_query_param(&item.descriptor.playback_uri, "size")
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|bytes| bytes / 1024.0 / 1024.0)
                    .unwrap_or(0.0)
            })
            .sum();

        let first_begin = items.first().map(|item| match local_offset {
            Some(offset) => correct_fake_utc(&item.time_span.start_time, offset)
                .unwrap_or_else(|_| item.time_span.start_time.clone()),
            None => item.time_span.start_time.clone(),
        });

        let last_end = items.last().map(|item| match local_offset {
            Some(offset) => correct_fake_utc(&item.time_span.end_time, offset)
                .unwrap_or_else(|_| item.time_span.end_time.clone()),
            None => item.time_span.end_time.clone(),
        });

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
        clip_time: Duration,
    ) -> Result<Vec<Recording>> {
        self.get_recordings(time, clip_time).await
    }

    async fn download_recording(
        &self,
        recordings: &[Recording],
        event_time: DateTime<Utc>,
        clip_time: Duration,
        target_name: String,
    ) -> Result<String> {
        let recording = match get_chosen_isapi_recording(recordings, event_time) {
            Some(recording) => recording,
            None => bail!("No recordings found"),
        };

        let (offset_secs, duration_secs) =
            compute_isapi_clip_window(&recording, event_time, clip_time)?;

        let raw_name = format!("./{target_name}.raw.mp4");
        tracing::info!("download_recording -> downloading raw block from ISAPI");
        self.download_raw_to_path(&recording.name, Path::new(&raw_name))
            .await?;
        tracing::info!("download_recording -> raw block {raw_name:?} downloaded from camera");

        let output_file = format!("./{target_name}.mp4");

        if let Err(err) = ffmpeg_trim_and_convert(
            Path::new(&raw_name),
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
            Ok(raw_name)
        } else {
            tracing::info!(
                "file {output_file:?} succesfully codified with ffmpeg. deleting raw block:{raw_name:?}"
            );
            tokio::fs::remove_file(&raw_name).await.ok();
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
        let final_path = format!("{target_stem}.mp4");
        let tmp_path = format!("{final_path}.tmp");
        if let Some(parent) = Path::new(&final_path).parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        if let Err(err) = self
            .download_raw_to_path(&segment.name, Path::new(&tmp_path))
            .await
        {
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

    async fn set_optical_zoom(&self, _zoom: u8) -> anyhow::Result<()> {
        anyhow::bail!("not implemented");
    }

    async fn reboot(&self) -> anyhow::Result<()> {
        let url = format!("{}/ISAPI/System/reboot", self.base_url());
        let resp = self
            .http
            .put(&url)
            .basic_auth(&self.user, Some(&self.password))
            .send()
            .await
            .with_context(|| format!("failed to send reboot request to {url}"))?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

        if !status.is_success() {
            bail!("ISAPI reboot failed with HTTP {status}: {body}");
        }

        if let Ok(response_status) = quick_xml::de::from_str::<ResponseStatus>(&body)
            && response_status.status_code != 1
            && !response_status.status_string.eq_ignore_ascii_case("ok")
        {
            bail!(
                "ISAPI reboot returned non-ok status: code={}, string={}, sub={}",
                response_status.status_code,
                response_status.status_string,
                response_status.sub_status_code
            );
        }

        tracing::info!("Hikvision camera reboot command issued successfully");
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename = "ResponseStatus")]
struct ResponseStatus {
    #[serde(rename = "requestURL", default)]
    _request_url: Option<String>,
    #[serde(rename = "statusCode", default)]
    status_code: i32,
    #[serde(rename = "statusString", default)]
    status_string: String,
    #[serde(rename = "subStatusCode", default)]
    sub_status_code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename = "CMSearchResult")]
struct CmSearchResult {
    #[serde(rename = "responseStatusStrg", default)]
    response_status_strg: Option<String>,
    #[serde(rename = "numOfMatches", default)]
    _num_of_matches: Option<usize>,
    #[serde(rename = "matchList", default)]
    match_list: MatchList,
}

#[derive(Debug, Deserialize, Default)]
struct MatchList {
    #[serde(rename = "searchMatchItem", default)]
    items: Vec<SearchMatchItem>,
}

#[derive(Debug, Deserialize)]
struct SearchMatchItem {
    #[serde(rename = "timeSpan")]
    time_span: TimeSpan,
    #[serde(rename = "mediaSegmentDescriptor")]
    descriptor: MediaSegmentDescriptor,
}

#[derive(Debug, Deserialize)]
struct TimeSpan {
    #[serde(rename = "startTime")]
    start_time: String,
    #[serde(rename = "endTime")]
    end_time: String,
}

#[derive(Debug, Deserialize)]
struct MediaSegmentDescriptor {
    #[serde(rename = "playbackURI")]
    playback_uri: String,
}

#[allow(dead_code)]
fn build_search_body(
    track_id: u32,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    search_id: &str,
    position: u32,
    max_results: u32,
) -> String {
    build_search_body_with_filter(track_id, start, end, search_id, position, max_results, true)
}

fn build_search_body_with_filter(
    track_id: u32,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    search_id: &str,
    position: u32,
    max_results: u32,
    include_motion_filter: bool,
) -> String {
    let metadata_block = if include_motion_filter {
        "\n  <metadataList>\n    <metadataDescriptor>//metadata.psia.org/VideoMotion</metadataDescriptor>\n  </metadataList>"
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<CMSearchDescription>
  <searchID>{search_id}</searchID>
  <trackList>
    <trackID>{track_id}</trackID>
  </trackList>
  <timeSpanList>
    <timeSpan>
      <startTime>{}</startTime>
      <endTime>{}</endTime>
    </timeSpan>
  </timeSpanList>
  <maxResults>{max_results}</maxResults>
  <searchResultPostion>{position}</searchResultPostion>{metadata_block}
</CMSearchDescription>"#,
        start.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        end.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    )
}

fn build_download_body(playback_uri: &str) -> String {
    let escaped = quick_xml::escape::escape(playback_uri);
    format!(
        r#"<?xml version="1.0"?><downloadRequest><playbackURI>{escaped}</playbackURI></downloadRequest>"#
    )
}

fn extract_query_param<'a>(uri: &'a str, key: &str) -> Option<&'a str> {
    let query = uri.split('?').nth(1)?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn parse_isapi_time(time_string: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(time_string)
        .map(|dt| dt.with_timezone(&Utc))
        .with_context(|| format!("cannot parse ISAPI timestamp: {time_string}"))
}

fn fake_utc_with_offset(real: DateTime<Utc>, local_offset: FixedOffset) -> DateTime<Utc> {
    real + Duration::seconds(local_offset.local_minus_utc() as i64)
}

fn correct_fake_utc_dt(wire_time: &str, local_offset: FixedOffset) -> Result<DateTime<Utc>> {
    let fake = parse_isapi_time(wire_time)?;
    Ok(fake - Duration::seconds(local_offset.local_minus_utc() as i64))
}

fn correct_fake_utc(wire_time: &str, local_offset: FixedOffset) -> Result<String> {
    let real = correct_fake_utc_dt(wire_time, local_offset)?;
    Ok(real.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn normalize_isapi_matches(
    items: Vec<SearchMatchItem>,
    local_offset: Option<FixedOffset>,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> Vec<RecordingSegment> {
    let mut segments: Vec<RecordingSegment> = items
        .into_iter()
        .filter_map(|item| {
            let (begin, end) = match local_offset {
                Some(offset) => (
                    correct_fake_utc_dt(&item.time_span.start_time, offset).ok()?,
                    correct_fake_utc_dt(&item.time_span.end_time, offset).ok()?,
                ),
                None => (
                    parse_isapi_time(&item.time_span.start_time).ok()?,
                    parse_isapi_time(&item.time_span.end_time).ok()?,
                ),
            };
            if end <= begin {
                return None;
            }
            let size_mb = extract_query_param(&item.descriptor.playback_uri, "size")
                .and_then(|s| s.parse::<f64>().ok())
                .map(|bytes| bytes / 1024.0 / 1024.0)
                .unwrap_or(0.0);
            let seg = RecordingSegment::new(item.descriptor.playback_uri, begin, end, size_mb);
            seg.intersects(range_start, range_end).then_some(seg)
        })
        .collect();
    segments.sort_by_key(|s| s.begin);
    segments
}

pub fn get_chosen_isapi_recording(
    recordings: &[Recording],
    event_time: DateTime<Utc>,
) -> Option<Recording> {
    let parsed: Vec<(&Recording, DateTime<Utc>, DateTime<Utc>)> = recordings
        .iter()
        .filter_map(|r| {
            let begin = parse_isapi_time(&r.begin).ok()?;
            let end = parse_isapi_time(&r.end).ok()?;
            Some((r, begin, end))
        })
        .collect();

    // Prefer recordings where event_time falls inside [begin, end)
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

fn compute_isapi_clip_window(
    recording: &Recording,
    time: DateTime<Utc>,
    clip_time: Duration,
) -> Result<(f64, f64)> {
    let (clamped_start, clamped_end) = get_clip_interval_clamped(time, clip_time);

    let recording_start =
        parse_isapi_time(&recording.begin).context("cannot parse recording begin time")?;
    let recording_end =
        parse_isapi_time(&recording.end).context("cannot parse recording end time")?;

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
        "download_recording -> time:{time:?} recording:{recording_start:?}-{recording_end:?} \
        window:{window_start:?}-{window_end:?} offset:{offset_secs:?} duration:{duration_secs:?}"
    );

    Ok((offset_secs, duration_secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn test_parse_cm_search_result_ok() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CMSearchResult version="2.0" xmlns="http://www.hikvision.com/ver20/XMLSchema">
    <searchID>C6022BA1-BB30-0001-B811-95A517711717</searchID>
    <responseStatus>true</responseStatus>
    <responseStatusStrg>OK</responseStatusStrg>
    <numOfMatches>1</numOfMatches>
    <matchList>
        <searchMatchItem>
            <timeSpan>
                <startTime>2026-11-18T10:00:00Z</startTime>
                <endTime>2026-11-18T10:15:00Z</endTime>
            </timeSpan>
            <mediaSegmentDescriptor>
                <playbackURI>rtsp://192.168.1.17/Streaming/tracks/101/?starttime=20261118T100000Z&amp;endtime=20261118T101500Z&amp;size=10485760</playbackURI>
            </mediaSegmentDescriptor>
        </searchMatchItem>
    </matchList>
</CMSearchResult>"#;

        let parsed: CmSearchResult = quick_xml::de::from_str(xml).expect("must parse XML");
        assert_eq!(parsed.response_status_strg.as_deref(), Some("OK"));
        assert_eq!(parsed.match_list.items.len(), 1);
        assert_eq!(
            parsed.match_list.items[0].time_span.start_time,
            "2026-11-18T10:00:00Z"
        );
    }

    #[test]
    fn test_parse_cm_search_result_more() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CMSearchResult version="2.0">
    <responseStatusStrg>MORE</responseStatusStrg>
    <numOfMatches>2</numOfMatches>
    <matchList>
        <searchMatchItem>
            <timeSpan>
                <startTime>2026-11-18T00:00:00Z</startTime>
                <endTime>2026-11-18T01:00:00Z</endTime>
            </timeSpan>
            <mediaSegmentDescriptor>
                <playbackURI>rtsp://192.168.1.17/test1</playbackURI>
            </mediaSegmentDescriptor>
        </searchMatchItem>
        <searchMatchItem>
            <timeSpan>
                <startTime>2026-11-18T01:00:00Z</startTime>
                <endTime>2026-11-18T02:00:00Z</endTime>
            </timeSpan>
            <mediaSegmentDescriptor>
                <playbackURI>rtsp://192.168.1.17/test2</playbackURI>
            </mediaSegmentDescriptor>
        </searchMatchItem>
    </matchList>
</CMSearchResult>"#;

        let parsed: CmSearchResult = quick_xml::de::from_str(xml).expect("must parse XML");
        assert_eq!(parsed.response_status_strg.as_deref(), Some("MORE"));
        assert_eq!(parsed.match_list.items.len(), 2);
    }

    #[test]
    fn test_parse_response_status() {
        let xml = r#"<ResponseStatus xmlns="http://www.isapi.org/ver20/XMLSchema" version="2.0">
<requestURL>/ISAPI/System/reboot</requestURL>
<statusCode>1</statusCode>
<statusString>OK</statusString>
<subStatusCode>ok</subStatusCode>
</ResponseStatus>"#;

        let parsed: ResponseStatus = quick_xml::de::from_str(xml).expect("must parse XML");
        assert_eq!(parsed.status_code, 1);
        assert_eq!(parsed.status_string, "OK");
        assert_eq!(parsed.sub_status_code, "ok");
    }

    #[test]
    fn build_search_body_omits_motion_filter_for_broad_search_and_includes_for_fallback() {
        let start = Utc.with_ymd_and_hms(2026, 12, 4, 0, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap();

        let broad = build_search_body_with_filter(101, start, end, "id-1", 0, 40, false);
        assert!(!broad.contains("VideoMotion"));
        assert!(!broad.contains("<metadataList>"));

        let filtered = build_search_body_with_filter(101, start, end, "id-1", 0, 40, true);
        assert!(filtered.contains("//metadata.psia.org/VideoMotion"));
    }

    async fn spawn_isapi_mock_server<F>(handler: F) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, usize) -> (u16, String) + Send + Sync + 'static,
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut idx = 0usize;
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, body) = handler(req, idx);
                idx += 1;
                let reason = if status == 200 { "OK" } else { "Bad Request" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn isapi_get_recordings_range_uses_broad_search_and_normalizes_segments() {
        let saw_motion_filter = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = saw_motion_filter.clone();

        let (addr, _server) = spawn_isapi_mock_server(move |req, _idx| {
            if req.contains("VideoMotion") {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CMSearchResult version="2.0">
  <responseStatusStrg>OK</responseStatusStrg>
  <matchList>
    <searchMatchItem>
      <timeSpan>
        <startTime>2026-12-04T11:00:00Z</startTime>
        <endTime>2026-12-04T11:30:00Z</endTime>
      </timeSpan>
      <mediaSegmentDescriptor>
        <playbackURI>rtsp://cam/tracks/101/?starttime=20261204T110000Z&amp;endtime=20261204T113000Z&amp;size=2097152</playbackURI>
      </mediaSegmentDescriptor>
    </searchMatchItem>
    <searchMatchItem>
      <timeSpan>
        <startTime>2026-12-04T09:00:00Z</startTime>
        <endTime>2026-12-04T09:10:00Z</endTime>
      </timeSpan>
      <mediaSegmentDescriptor>
        <playbackURI>rtsp://cam/tracks/101/?starttime=20261204T090000Z&amp;endtime=20261204T091000Z&amp;size=1048576</playbackURI>
      </mediaSegmentDescriptor>
    </searchMatchItem>
  </matchList>
</CMSearchResult>"#;
            (200, xml.to_string())
        })
        .await;

        let client = HikvisionIsapiApiCameraClient::new(
            addr.to_string(),
            "admin".to_string(),
            "pass".to_string(),
            false,
        );
        let start = Utc.with_ymd_and_hms(2026, 12, 4, 8, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();
        let segments = client.get_recordings_range(start, end).await.unwrap();

        assert!(!saw_motion_filter.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].begin, Utc.with_ymd_and_hms(2026, 12, 4, 9, 0, 0).unwrap());
        assert_eq!(segments[0].duration_secs, 600);
        assert!((segments[0].size_mb - 1.0).abs() < 1e-6);
        assert_eq!(segments[1].begin, Utc.with_ymd_and_hms(2026, 12, 4, 11, 0, 0).unwrap());
        assert_eq!(segments[1].duration_secs, 1800);
    }

    #[tokio::test]
    async fn isapi_get_recordings_range_falls_back_to_videomotion_when_broad_fails_or_empty() {
        let (addr, _server) = spawn_isapi_mock_server(|req, _idx| {
            if !req.contains("VideoMotion") {
                return (400, "<ResponseStatus><statusCode>4</statusCode></ResponseStatus>".to_string());
            }
            let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CMSearchResult version="2.0">
  <responseStatusStrg>OK</responseStatusStrg>
  <matchList>
    <searchMatchItem>
      <timeSpan>
        <startTime>2026-12-04T10:00:00Z</startTime>
        <endTime>2026-12-04T10:05:00Z</endTime>
      </timeSpan>
      <mediaSegmentDescriptor>
        <playbackURI>rtsp://cam/tracks/101/?size=524288</playbackURI>
      </mediaSegmentDescriptor>
    </searchMatchItem>
  </matchList>
</CMSearchResult>"#;
            (200, xml.to_string())
        })
        .await;

        let client = HikvisionIsapiApiCameraClient::new(
            addr.to_string(),
            "admin".to_string(),
            "pass".to_string(),
            false,
        );
        let start = Utc.with_ymd_and_hms(2026, 12, 4, 8, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();
        let segments = client.get_recordings_range(start, end).await.unwrap();

        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].duration_secs, 300);
        assert!((segments[0].size_mb - 0.5).abs() < 1e-6);
    }

    #[test]
    fn isapi_normalize_matches_compensates_fake_utc() {
        let offset = FixedOffset::east_opt(3600).unwrap();
        let start = Utc.with_ymd_and_hms(2026, 12, 4, 9, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 4, 11, 0, 0).unwrap();
        let items = vec![SearchMatchItem {
            time_span: TimeSpan {
                // TVF-1103 labels local 10:30 (+01:00) as 10:30Z -> real UTC is 09:30Z
                start_time: "2026-12-04T10:30:00Z".to_string(),
                end_time: "2026-12-04T10:45:00Z".to_string(),
            },
            descriptor: MediaSegmentDescriptor {
                playback_uri: "rtsp://cam/101?size=1048576".to_string(),
            },
        }];

        let segments = normalize_isapi_matches(items, Some(offset), start, end);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].begin, Utc.with_ymd_and_hms(2026, 12, 4, 9, 30, 0).unwrap());
        assert_eq!(segments[0].end, Utc.with_ymd_and_hms(2026, 12, 4, 9, 45, 0).unwrap());
    }

    #[tokio::test]
    async fn isapi_download_recording_segment_raw_downloads_full_mp4_and_marks_reusable() {
        let payload = b"ISAPI_RAW_MP4_BYTES";
        let (addr, _server) = spawn_isapi_mock_server(move |req, _| {
            assert!(req.contains("/ISAPI/ContentMgmt/download"));
            assert!(req.contains("rtsp://cam/101"));
            (200, String::from_utf8_lossy(payload).to_string())
        })
        .await;

        let client = HikvisionIsapiApiCameraClient::new(
            addr.to_string(),
            "admin".to_string(),
            "pass".to_string(),
            false,
        );
        let seg = RecordingSegment::new(
            "rtsp://cam/101?starttime=20261204T100000Z&endtime=20261204T101500Z",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 0).unwrap(),
            2.0,
        );
        let tmp_dir = std::env::temp_dir().join(format!("oet_isapi_raw_{}", uuid::Uuid::new_v4()));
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
        assert!(downloaded.file_path.ends_with(".mp4"));
        assert_eq!(tokio::fs::read(&downloaded.file_path).await.unwrap(), payload);

        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    }
}
