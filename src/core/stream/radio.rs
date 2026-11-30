use crate::core::types::RadioStation;
use serde::Deserialize;
use std::time::Duration;
use url::Url;

const RADIO_SERVERS: &[&str] = &[
    "https://de1.api.radio-browser.info",
    "https://nl1.api.radio-browser.info",
    "https://at1.api.radio-browser.info",
];

#[derive(Debug, Deserialize)]
struct RawStation {
    stationuuid: Option<String>,
    name: Option<String>,
    url_resolved: Option<String>,
    url: Option<String>,
    countrycode: Option<String>,
    codec: Option<String>,
    bitrate: Option<u32>,
    tags: Option<String>,
    hls: Option<u8>,
}

/// Curated list of reliable, high-quality music stations (no bot-farmed spam).
pub fn curated_stations() -> Vec<RadioStation> {
    let entries: &[(&str, &str, &str, &str, u32, &str)] = &[
        (
            "Radio Paradise — Main Mix (FLAC)",
            "https://stream.radioparadise.com/flac",
            "US",
            "FLAC",
            900,
            "eclectic, rock, indie, lossless",
        ),
        (
            "Radio Paradise — Rock Mix (FLAC)",
            "https://stream.radioparadise.com/rock-flac",
            "US",
            "FLAC",
            900,
            "rock, alt, indie, lossless",
        ),
        (
            "Radio Paradise — Mellow Mix (FLAC)",
            "https://stream.radioparadise.com/mellow-flac",
            "US",
            "FLAC",
            900,
            "chill, mellow, acoustic, lossless",
        ),
        (
            "SomaFM — Groove Salad",
            "https://ice2.somafm.com/groovesalad-256-mp3",
            "US",
            "MP3",
            256,
            "ambient, downtempo, chill",
        ),
        (
            "SomaFM — DEF CON Radio",
            "https://ice2.somafm.com/defcon-256-mp3",
            "US",
            "MP3",
            256,
            "electronic, hacker, cyberpunk",
        ),
        (
            "SomaFM — Vaporwaves",
            "https://ice2.somafm.com/vaporwaves-128-mp3",
            "US",
            "MP3",
            128,
            "vaporwave, synth, retro",
        ),
        (
            "SomaFM — Space Station Soma",
            "https://ice2.somafm.com/spacestation-128-mp3",
            "US",
            "MP3",
            128,
            "ambient, space, electronic",
        ),
        (
            "SomaFM — Indie Pop Rocks!",
            "https://ice2.somafm.com/indiepop-128-mp3",
            "US",
            "MP3",
            128,
            "indie, pop, rock",
        ),
        (
            "Nightride FM — Synthwave",
            "https://stream.nightride.fm/nightride.mp3",
            "US",
            "MP3",
            320,
            "synthwave, retrowave, outrun",
        ),
        (
            "Nightride FM — Chillsynth",
            "https://stream.nightride.fm/chillsynth.mp3",
            "US",
            "MP3",
            320,
            "chillsynth, ambient, synthwave",
        ),
        (
            "Nightwave Plaza — Vaporwave",
            "https://radio.plaza.one/mp3",
            "US",
            "MP3",
            128,
            "vaporwave, future funk",
        ),
        (
            "Radio Record — Main",
            "https://radiorecord.hostingradio.ru/rr_main96.aacp",
            "RU",
            "AAC",
            96,
            "dance, edm, electronic",
        ),
        (
            "Radio Record — Phonk",
            "https://radiorecord.hostingradio.ru/phonk96.aacp",
            "RU",
            "AAC",
            96,
            "phonk, drift, bass",
        ),
        (
            "Radio Record — Chill-Out",
            "https://radiorecord.hostingradio.ru/chil96.aacp",
            "RU",
            "AAC",
            96,
            "chillout, lounge, ambient",
        ),
        (
            "Radio Record — Rock",
            "https://radiorecord.hostingradio.ru/rock96.aacp",
            "RU",
            "AAC",
            96,
            "rock, alternative",
        ),
        (
            "Radio Record — Synthwave",
            "https://radiorecord.hostingradio.ru/synth96.aacp",
            "RU",
            "AAC",
            96,
            "synthwave, retro",
        ),
        (
            "Europa Plus",
            "https://ep256.hostingradio.ru:8052/europaplus256.mp3",
            "RU",
            "MP3",
            256,
            "pop, hits, top 40",
        ),
        (
            "Radio Maximum",
            "https://maximum.hostingradio.ru/maximum96.aacp",
            "RU",
            "AAC",
            96,
            "rock, alternative, indie",
        ),
        (
            "Наше Радио",
            "https://nashe1.hostingradio.ru/nashe-256",
            "RU",
            "MP3",
            256,
            "russian rock",
        ),
        (
            "Jazz24",
            "https://live.wostreaming.net/direct/ppm-jazz24mp3-ibc1",
            "US",
            "MP3",
            128,
            "jazz, smooth, classic",
        ),
        (
            "Dance Wave!",
            "https://dancewave.online/dance.mp3",
            "HU",
            "MP3",
            128,
            "dance, club, electronic",
        ),
    ];

    entries
        .iter()
        .enumerate()
        .map(|(i, &(name, url, country, codec, bitrate, tags))| RadioStation {
            uuid: format!("curated-{i:02}"),
            name: name.to_string(),
            url_resolved: url.to_string(),
            country: country.to_string(),
            codec: codec.to_string(),
            bitrate,
            tags: tags.to_string(),
        })
        .collect()
}

pub fn search_radio_stations(query: &str) -> Result<Vec<RadioStation>, String> {
    let q = query.trim();

    // Default open: curated high-quality music stations (no spam)
    if q.is_empty() {
        return Ok(curated_stations());
    }

    // Direct stream URL entered by user
    if q.starts_with("http://") || q.starts_with("https://") {
        return Ok(vec![RadioStation {
            uuid: format!("direct:{q}"),
            name: q.to_string(),
            url_resolved: q.to_string(),
            country: "URL".to_string(),
            codec: "STREAM".to_string(),
            bitrate: 0,
            tags: "прямой поток".to_string(),
        }]);
    }

    // First match locally in curated list, then query radio-browser.info sorted by real clickcount
    let q_lower = q.to_lowercase();
    let mut results: Vec<RadioStation> = curated_stations()
        .into_iter()
        .filter(|s| {
            s.name.to_lowercase().contains(&q_lower) || s.tags.to_lowercase().contains(&q_lower)
        })
        .collect();

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .user_agent("term-player/0.1 (https://github.com/local/term-player)")
        .build()
        .new_agent();

    let mut last_err = String::from("Нет ответа от radio-browser.info");
    for base in RADIO_SERVERS {
        let Ok(mut u) = Url::parse(&format!("{base}/json/stations/search")) else {
            continue;
        };
        {
            let mut pairs = u.query_pairs_mut();
            pairs.append_pair("name", q);
            pairs.append_pair("limit", "40");
            pairs.append_pair("order", "clickcount");
            pairs.append_pair("reverse", "true");
            pairs.append_pair("hidebroken", "true");
            pairs.append_pair("bitrateMin", "64");
        }

        match agent.get(u.as_str()).call() {
            Ok(mut resp) => {
                if let Ok(raw_list) = resp.body_mut().read_json::<Vec<RawStation>>() {
                    for s in raw_list {
                        if s.hls.unwrap_or(0) != 0 {
                            continue;
                        }
                        let Some(url) = s
                            .url_resolved
                            .filter(|u| !u.trim().is_empty())
                            .or(s.url)
                        else {
                            continue;
                        };
                        let name = s.name.unwrap_or_default().trim().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        let uuid = s.stationuuid.unwrap_or_else(|| url.clone());
                        if !results.iter().any(|r| r.url_resolved == url) {
                            results.push(RadioStation {
                                uuid,
                                name,
                                url_resolved: url,
                                country: s.countrycode.unwrap_or_default(),
                                codec: s.codec.unwrap_or_else(|| "MP3".into()),
                                bitrate: s.bitrate.unwrap_or(0),
                                tags: s.tags.unwrap_or_default(),
                            });
                        }
                    }
                    return Ok(results);
                }
            }
            Err(e) => {
                last_err = format!("{e}");
            }
        }
    }

    if !results.is_empty() {
        return Ok(results);
    }
    Err(format!("Радио-каталог недоступен: {last_err}"))
}
