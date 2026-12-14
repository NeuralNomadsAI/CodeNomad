use super::*;
use crate::{
    backend::read_bytes_limited,
    missions::{Window, directory::digest_id},
};

// Keep the per-response cap and bound a logical read, including mutation readback.
const MAX_PAGES: usize = 256;
const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;

impl Backend {
    pub(super) async fn calendar_pages(
        &self,
        response: reqwest::Response,
        directory: Option<&str>,
    ) -> Result<CalendarOutcome> {
        let mut first = Some(response);
        let mut rows = Vec::new();
        let mut previous: Option<Window> = None;
        let mut restarted = false;
        let mut budget = MAX_LIST_BYTES;
        for number in 1..=MAX_PAGES {
            if budget == 0 {
                break;
            }
            let response = if let Some(response) = first.take() {
                response
            } else {
                let mut url = calendar_url(self, None, None, directory)?;
                if let Some(last) = &previous {
                    url.query_pairs_mut()
                        .append_pair("offset", &last.end.to_string())
                        .append_pair("order", &last.order);
                }
                self.calendar_read(url).send().await?
            };
            let status = response.status();
            if status != StatusCode::OK && (number == 1 || status == StatusCode::UNAUTHORIZED) {
                return decode_calendar_response(response).await;
            }
            let bytes = read_bytes_limited(response, CALENDAR_RESPONSE_BYTES.min(budget)).await?;
            budget -= bytes.len();
            let mut body: Value = serde_json::from_slice(&bytes)?;
            if status != StatusCode::OK {
                // A stale order is reported as calendar-unavailable on continuation GETs.
                let restart = previous.is_some()
                    && !restarted
                    && status == StatusCode::SERVICE_UNAVAILABLE
                    && body["code"] == "calendar-unavailable";
                settle_calendar(status, body)?;
                if !restart {
                    return Ok(CalendarOutcome::Unavailable);
                }
                rows.clear();
                previous = None;
                restarted = true;
                continue;
            }
            let Some(window) = body.as_object_mut().and_then(|v| v.remove("window")) else {
                if previous.is_some() {
                    return Err("missing Mission calendar window".into());
                }
                return settle_calendar(StatusCode::OK, body);
            };
            let window: Window = serde_json::from_value(window)?;
            let page: CalendarListResponse = serde_json::from_value(body)?;
            if !digest_id(&window.order)
                || window.offset != rows.len() as u64
                || window.end <= window.offset
                || window.end > window.total
                || window.end - window.offset != page.calendars.len() as u64
                || page.calendars.len() > 50
                || previous
                    .as_ref()
                    .is_some_and(|last| last.order != window.order || last.total != window.total)
            {
                return Err("invalid Mission calendar window".into());
            }
            rows.extend(page.calendars);
            if window.end == window.total {
                validate_calendar_list(&rows)?;
                return Ok(CalendarOutcome::Ok(rows));
            }
            previous = Some(window);
        }
        Err("Mission calendar read budget exhausted".into())
    }
}
