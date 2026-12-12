//! Ground a chat turn in the same immutable literature pages as an autonomous study.
//! The caller obtains approval for the exact public queries before calling search.
use athena_core::{network::NetworkPolicy, EngineError};
use athena_research::{
    autonomous::study::literature::{
        discover, open_article_body, Coverage, Discovery, EvidenceRecord, QueryPlan,
    },
    intelligence::live::LiveClient,
};
use athena_runtime::CancellationToken;
use athena_storage::DesktopStore;
use serde_json::{json, Value};
use std::{collections::BTreeSet, fmt::Write};

#[derive(Debug)]
pub(crate) struct Report {
    /// Treat titles, author names and excerpts as untrusted data in the model context.
    pub evidence: Value,
    pub markdown: String,
    /// Keep immutable receipts and the original rank order for native review validation.
    pub discovery: Discovery,
}

pub(crate) fn validate(queries: &[String]) -> Result<(), EngineError> {
    QueryPlan {
        queries: queries.to_vec(),
    }
    .validate()
}

pub(crate) async fn search(
    store: &DesktopStore,
    project: &str,
    queries: Vec<String>,
    cancel: &CancellationToken,
) -> Result<Report, EngineError> {
    let client = LiveClient::new(&NetworkPolicy::from_env()?)?;
    lookup(&client, store, project, queries, cancel).await
}

async fn lookup(
    client: &LiveClient,
    store: &DesktopStore,
    project: &str,
    queries: Vec<String>,
    cancel: &CancellationToken,
) -> Result<Report, EngineError> {
    // discover revalidates the plan and owns provider limits, cache, attribution,
    // identifier deduplication, and accession checks on open-access article XML.
    let plan = QueryPlan {
        queries: queries.clone(),
    };
    let discovery = discover(client, store, project, plan, cancel).await?;
    Ok(render(&queries, discovery))
}

fn provider(name: &str) -> &str {
    match name {
        "europe-pmc" => "Europe PMC",
        "crossref" => "Crossref",
        "ncbi-pmc" => "PubMed Central",
        other => other,
    }
}

fn excerpt_source(record: &EvidenceRecord) -> Option<&str> {
    if record
        .full_text_endpoint
        .as_deref()
        .is_some_and(|url| url.starts_with("https://eutils.ncbi.nlm.nih.gov/"))
        && record.full_text.is_some()
    {
        return Some("ncbi-pmc");
    }
    let source = record.text_source.as_ref()?;
    record
        .origins
        .iter()
        .find(|origin| origin.page.page == source.page && origin.page.index == source.index)
        .map(|origin| origin.provider.as_str())
}

// Keep bibliographic text on one line even in raw Markdown exports. Never use
// provider-supplied URLs as link destinations. discover constructs citation URLs
// from normalized DOI, PMID or PMCID values.
pub(super) fn line(s: &str, limit: usize) -> String {
    let mut text = String::new();
    for c in s.chars().filter(|c| {
        !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        if text.len() + c.len_utf8() > limit {
            text.push('…');
            break;
        }
        text.push(c);
    }
    text
}

pub(super) fn markdown(s: &str) -> String {
    let mut text = String::new();
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '[' | ']' | '<' | '>' | '`' | '*' | '_' | '~' | '&' | '|'
        ) {
            text.push('\\');
        }
        text.push(c);
    }
    text
}

/// Derive readable text only from previously verified open bodies. Keep it
/// local to the library. The export includes source digests and short excerpts.
pub(crate) fn reading_editions(
    store: &DesktopStore,
    project: &str,
    discovery: &Discovery,
) -> Result<Vec<(String, String)>, EngineError> {
    let mut books = Vec::new();
    for record in &discovery.records {
        let Some(body) = open_article_body(store, project, record)? else {
            continue;
        };
        let mut book = format!(
            "# {}\n\n{}\n\n",
            markdown(&line(&record.title, 512)),
            markdown(&line(&record.authors.join(" · "), 1024))
        );
        let _ = writeln!(
            book,
            "공개 원문 본문 · {} · 그림, 표와 수식의 원래 배치는 원문에서 확인하세요.\n",
            record.id
        );
        if let Some(url) = &record.url {
            let _ = writeln!(book, "<{url}>\n");
        }
        for paragraph in body.split("\n\n") {
            let plain = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
            if plain.is_empty() {
                continue;
            }
            let text = markdown(&line(&plain, plain.len()));
            if book.len() + text.len() + 4 > 2 * 1024 * 1024 - 128 {
                book.push_str("… 표시 용량을 넘은 뒷부분은 원문에서 확인하세요.\n");
                break;
            }
            let _ = writeln!(book, "{text}\n");
        }
        books.push((format!("article-{}.md", record.id), book));
    }
    Ok(books)
}

// Keep first-admitted IDs stable across searches. Interleave the existing and
// new ranks so that the bounded review prompt sees both sets of passages.
pub(crate) fn combine(
    mut prior: Discovery,
    mut next: Discovery,
    queries: &[String],
) -> Result<Report, EngineError> {
    for receipt in next.receipts {
        if !prior.receipts.contains(&receipt) {
            prior.receipts.push(receipt)
        }
    }
    prior.searches.append(&mut next.searches);
    let mut added = Vec::new();
    for mut row in next.records {
        let duplicate = prior.records.iter_mut().find(|r| {
            row.id == r.id
                || (row.doi.is_some() && row.doi == r.doi)
                || (row.url.is_some() && row.url == r.url)
        });
        let Some(record) = duplicate else {
            added.push(row);
            continue;
        };
        if record.doi.is_some() && row.doi.is_some() && row.doi != record.doi {
            return Err(EngineError::new(
                "conflicting_evidence",
                "Duplicate evidence IDs identify different papers.",
            ));
        }
        if row.coverage > record.coverage {
            row.id = record.id.clone();
            std::mem::swap(record, &mut row);
        }
        if record.doi.is_none() {
            record.doi = row.doi;
        }
        if record.url.is_none() {
            record.url = row.url;
        }
        if record.metadata_check.is_none() {
            record.metadata_check = row.metadata_check;
        }
        for origin in row.origins {
            if !record.origins.iter().any(|o| {
                o.page.page == origin.page.page
                    && o.page.index == origin.page.index
                    && o.edition == origin.edition
            }) {
                record.origins.push(origin);
            }
        }
    }
    let mut old = std::mem::take(&mut prior.records).into_iter();
    let mut fresh = added.into_iter();
    while old.len() + fresh.len() > 0 {
        prior.records.extend(old.next());
        prior.records.extend(fresh.next());
    }
    let mut terms = Vec::new();
    for q in prior.searches.iter().map(|s| &s.query).chain(queries) {
        if !terms.contains(q) {
            terms.push(q.clone())
        }
    }
    Ok(render(&terms, prior))
}

fn render(queries: &[String], discovery: Discovery) -> Report {
    // The bookshelf keeps the whole result set. Send a bounded set of complete,
    // citable records to the model, preferring records with text in provider rank order.
    let mut ranked = discovery.records.iter().collect::<Vec<_>>();
    ranked.sort_by_key(|r| r.excerpt.is_none());
    let total = discovery.records.len();
    let mut book = format!("# 논문 모음 · {}\n\n", queries[0]);
    let full = discovery
        .records
        .iter()
        .filter(|r| r.coverage == Coverage::OpenFullText)
        .count();
    let abstracts = discovery
        .records
        .iter()
        .filter(|r| r.coverage == Coverage::Abstract)
        .count();
    if total == 0 {
        book.push_str("이번 검색에서 확인한 논문이 없습니다.\n");
    } else {
        let _ = writeln!(book, "중복을 제외한 논문 {total}편 · 원문 발췌 {full}편 · 초록 발췌 {abstracts}편 · 서지 정보만 확인한 논문 {}편", total-full-abstracts);
    }
    if discovery.searches.iter().any(|s| s.error_code.is_some()) {
        book.push_str(
            "\n일부 검색에 실패했습니다. 마지막 검색 기록에서 누락된 출처를 확인하세요.\n",
        );
    }

    let mut records = Vec::new();
    let mut budget = 16 * 1024;
    for (i, record) in ranked.into_iter().enumerate() {
        let citation = i + 1;
        let title = line(&record.title, 512);
        let authors: Vec<_> = record.authors.iter().take(5).map(|a| line(a, 96)).collect();
        let sources: BTreeSet<_> = record.origins.iter().map(|o| o.provider.as_str()).collect();
        let text_source = excerpt_source(record);
        let fields = record.metadata_check.as_ref().map(|check| &check["fields"]);
        let differences: Vec<_> = [
            ("title", "제목"),
            ("year", "연도"),
            ("ordered_author_names", "저자명 또는 순서"),
        ]
        .into_iter()
        .filter(|(key, _)| fields.is_some_and(|m| m[*key] == false))
        .collect();

        let _ = writeln!(book, "\n## {citation}. {}\n", markdown(&title));
        let mut byline = authors.join(" · ");
        if record.authors.len() > authors.len() {
            let _ = write!(byline, " 외 {}명", record.authors.len() - authors.len());
        }
        if let Some(year) = record.year {
            if !byline.is_empty() {
                byline.push_str(" · ");
            }
            let _ = write!(byline, "{year}");
        }
        if !byline.is_empty() {
            let _ = writeln!(book, "{}", markdown(&byline));
        }
        let attribution = sources
            .iter()
            .map(|s| provider(s))
            .collect::<Vec<_>>()
            .join(" · ");
        let _ = writeln!(book, "{attribution} · {}", record.id);
        if let Some(url) = &record.url {
            let _ = writeln!(book, "<{url}>");
        }
        if !differences.is_empty() {
            let labels = differences
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(book, "출처 간 차이가 있는 항목 · {labels}");
        }
        if let Some(excerpt) = &record.excerpt {
            let kind = if record.coverage == Coverage::OpenFullText {
                "원문 발췌"
            } else {
                "초록 발췌"
            };
            let name = text_source.map(provider).unwrap_or(&attribution);
            let mut words = excerpt.split_whitespace();
            let preview = words.by_ref().take(20).collect::<Vec<_>>().join(" ");
            let suffix = if words.next().is_some() { " …" } else { "" };
            let _ = writeln!(
                book,
                "\n{kind} · {name}\n\n“{}{suffix}”",
                markdown(&line(&preview, 1100))
            );
        } else {
            book.push_str("\n서지 정보만 확인했습니다.\n");
        }

        let evidence = json!({
            "citation":citation, "id":record.id, "title":title, "year":record.year,
            "authors":authors, "author_count":record.authors.len(),
            "doi":record.doi, "url":record.url, "sources":sources,
            "coverage":record.coverage, "excerpt":record.excerpt, "excerpt_source":text_source,
            "metadata_differences":differences.iter().map(|(key,_)|key).collect::<Vec<_>>(),
            "full_text_sha256":record.full_text.as_ref().map(|file|&file.sha256),
            "origins":record.origins.iter().filter_map(|o| {
                let search = discovery.searches.iter().position(|s|s.page.as_ref()==Some(&o.page.page))?;
                Some(json!({"search":search+1,"row":o.page.index+1}))
            }).collect::<Vec<_>>(),
        });
        let size = evidence.to_string().len();
        if size <= budget {
            budget -= size;
            records.push(evidence);
        }
    }
    book.push_str("\n## 검색 기록\n");
    let mut searches = Vec::new();
    for (i, search) in discovery.searches.iter().enumerate() {
        let status = match search.records {
            Some(n) if search.cached => format!("저장된 결과 {n}편"),
            Some(n) => format!("검색 결과 {n}편"),
            None => format!(
                "검색 실패 ({})",
                search.error_code.as_deref().unwrap_or("unknown")
            ),
        };
        let _ = writeln!(
            book,
            "\n{}. {} · {} · {status}",
            i + 1,
            provider(&search.provider),
            search.query
        );
        searches.push(json!({
            "search":i+1, "provider":search.provider, "query":search.query, "count":search.records,
            "cached":search.cached, "error_code":search.error_code,
            "page_sha256":search.page.as_ref().map(|r|&r.sha256),
        }));
    }
    Report {
        evidence: json!({"queries":queries,"total":total,"truncated":records.len()<total,"records":records,"searches":searches}),
        markdown: book,
        discovery,
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{fixture, fixture_query, store};
