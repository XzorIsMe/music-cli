use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;
use symphonia::core::io::MediaSource;

const PAGE_SIZE: usize = 256 * 1024; // 256 KiB per HTTP Range page
const MAX_CACHED_PAGES: usize = 96; // ~24 MiB LRU RAM budget

/// Seekable HTTP Range MediaSource with 256 KiB paged LRU cache.
/// Lets Symphonia play M4A (even with `moov` at EOF) and WebM/Opus over HTTP immediately with full seek.
pub struct RangeMediaSource {
    agent: ureq::Agent,
    url: String,
    headers: Vec<(String, String)>,
    total_len: Option<u64>,
    seekable: bool,
    pos: u64,
    cache: HashMap<u64, Vec<u8>>,
    lru: VecDeque<u64>,
}

impl RangeMediaSource {
    pub fn open(url: String, headers: Vec<(String, String)>) -> Result<Self, String> {
        let agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(15)))
            .timeout_recv_body(Some(Duration::from_secs(20)))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) term-player/0.1")
            .build()
            .new_agent();

        // Probe first page (0..PAGE_SIZE-1) with Accept-Encoding: identity
        let mut req = agent
            .get(&url)
            .header("Accept-Encoding", "identity")
            .header("Range", &format!("bytes=0-{}", PAGE_SIZE - 1));
        for (k, v) in &headers {
            if !k.eq_ignore_ascii_case("accept-encoding") && !k.eq_ignore_ascii_case("range") {
                req = req.header(k.as_str(), v.as_str());
            }
        }

        let mut resp = req
            .call()
            .map_err(|e| format!("Ошибка HTTP-потока: {e}"))?;
        let status = resp.status().as_u16();

        let (total_len, seekable) = if status == 206 {
            let total = resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_total);
            (total, total.is_some())
        } else {
            let cl = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            (cl, false)
        };

        let mut first_page = Vec::with_capacity(PAGE_SIZE);
        let mut reader = resp.body_mut().as_reader().take(PAGE_SIZE as u64);
        reader
            .read_to_end(&mut first_page)
            .map_err(|e| format!("Ошибка чтения начала потока: {e}"))?;

        let mut cache = HashMap::new();
        let mut lru = VecDeque::new();
        if !first_page.is_empty() {
            cache.insert(0, first_page);
            lru.push_back(0);
        }

        Ok(Self {
            agent,
            url,
            headers,
            total_len,
            seekable,
            pos: 0,
            cache,
            lru,
        })
    }

    fn fetch_page(&mut self, page_idx: u64) -> io::Result<&[u8]> {
        if self.cache.contains_key(&page_idx) {
            return Ok(self.cache.get(&page_idx).map(|v| v.as_slice()).unwrap_or(&[]));
        }

        let start = page_idx * PAGE_SIZE as u64;
        if let Some(total) = self.total_len
            && start >= total
        {
            return Ok(&[]);
        }

        let end = match self.total_len {
            Some(total) => (start + PAGE_SIZE as u64 - 1).min(total.saturating_sub(1)),
            None => start + PAGE_SIZE as u64 - 1,
        };

        let mut req = self
            .agent
            .get(&self.url)
            .header("Accept-Encoding", "identity")
            .header("Range", &format!("bytes={start}-{end}"));
        for (k, v) in &self.headers {
            if !k.eq_ignore_ascii_case("accept-encoding") && !k.eq_ignore_ascii_case("range") {
                req = req.header(k.as_str(), v.as_str());
            }
        }

        let mut resp = req
            .call()
            .map_err(|e| io::Error::other(format!("HTTP Range error: {e}")))?;

        let mut data = Vec::with_capacity(PAGE_SIZE);
        resp.body_mut()
            .as_reader()
            .take(PAGE_SIZE as u64)
            .read_to_end(&mut data)?;

        if self.lru.len() >= MAX_CACHED_PAGES
            && let Some(old) = self.lru.pop_front()
        {
            self.cache.remove(&old);
        }
        self.cache.insert(page_idx, data);
        self.lru.push_back(page_idx);
        Ok(self.cache.get(&page_idx).map(|v| v.as_slice()).unwrap_or(&[]))
    }
}

impl Read for RangeMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(total) = self.total_len
            && self.pos >= total
        {
            return Ok(0);
        }

        let page_idx = self.pos / PAGE_SIZE as u64;
        let offset = (self.pos % PAGE_SIZE as u64) as usize;
        let page = self.fetch_page(page_idx)?;
        if offset >= page.len() {
            return Ok(0);
        }
        let avail = (page.len() - offset).min(buf.len());
        buf[..avail].copy_from_slice(&page[offset..offset + avail]);
        self.pos += avail as u64;
        Ok(avail)
    }
}

impl Seek for RangeMediaSource {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        if !self.seekable {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HTTP stream is not seekable",
            ));
        }
        let next: i64 = match style {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let total = self.total_len.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "Unknown content length")
                })?;
                total as i64 + delta
            }
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Negative seek position",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

impl MediaSource for RangeMediaSource {
    fn is_seekable(&self) -> bool {
        self.seekable
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len
    }
}

fn parse_content_range_total(header: &str) -> Option<u64> {
    // e.g. "bytes 0-262143/4839201"
    let (_, total_str) = header.split_once('/')?;
    if total_str.trim() == "*" {
        return None;
    }
    total_str.trim().parse::<u64>().ok()
}
