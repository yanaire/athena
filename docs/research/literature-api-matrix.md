# Literature APIs in the native workspace

The **Results → Literature** search runs on the desktop host. Set the environment variables below on that host. A fresh request that needs a missing credential returns `PendingCredentials`. A matching page already cached in the project can be opened without credentials. Provider documentation was reviewed on 2026-12-02.

| Provider and official GET endpoint | Service access and Athena configuration | Provider rate limits | License and terms of use | Loopback fixture / live HTTPS |
| --- | --- | --- | --- | --- |
| Crossref · `https://api.crossref.org/works` | Public. Optional `ATHENA_LITERATURE_EMAIL` supplies `mailto` for the polite pool. | For bibliographic queries the access guide lists 1 request/s and 1 concurrent request in the public pool, 3/s and 3 concurrent in the polite pool. Response headers give the applicable limits. | Most bibliographic metadata is freely reusable. Abstracts can carry publisher or author copyright. [REST API](https://www.crossref.org/documentation/retrieve-metadata/rest-api/) · [Access and limits](https://www.crossref.org/documentation/retrieve-metadata/rest-api/access-and-authentication/) | Offset search · blocked / pending |
| OpenAlex · `https://api.openalex.org/works` | Basic queries allow anonymous access. Athena requires `OPENALEX_API_KEY` as `api_key` for cursor paging. | General limits are 10 requests/s anonymously and 30/s with a free key. Complex searches have lower limits. The free key has a $1 daily usage allowance. | OpenAlex data is CC0. Linked copies have their own licenses. [Authentication and limits](https://help.openalex.org/api/authentication/) · [Licenses](https://help.openalex.org/data/licenses/) | Opaque cursor search · blocked / pending |
| PubMed / NCBI · `https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi` then `esummary.fcgi` on the same path | Athena sends `db=pubmed`, `tool=athena` and requires `ATHENA_LITERATURE_EMAIL`. An NCBI account key in `NCBI_API_KEY` is optional. | Default 3 requests/s per IP, normally 10/s with a key. Each ID search and summary fetch counts as a request. | NLM indexes others’ work. Abstracts and linked articles can be copyrighted. [E-utilities](https://www.ncbi.nlm.nih.gov/books/NBK25497/) · [Limits](https://support.nlm.nih.gov/kbArticle/?pn=KA-05510) · [NLM rights notice](https://pubmed.ncbi.nlm.nih.gov/disclaimer/) | ID search + summary, offset pages · blocked / pending |
| Europe PMC · `https://www.ebi.ac.uk/europepmc/webservices/rest/search` | Public Articles REST API. No key for this search. Athena requests core records as JSON. | The cited Articles REST guide gives no numeric search quota. Athena spaces requests by at least 100 ms in this process. | Rights vary by article. Automated full-text retrieval is limited to the designated services and eligible subset. [Articles API](https://europepmc.org/RestfulWebService) · [Copyright](https://europepmc.org/Copyright) | Cursor-mark search · blocked / pending |
| Semantic Scholar · `https://api.semanticscholar.org/graph/v1/paper/search` | Many endpoints accept anonymous requests. Athena requires `SEMANTIC_SCHOLAR_API_KEY` and sends it in the `x-api-key` header. | Introductory keys allow 1 request/s. The published anonymous allowance of 1,000/s is shared across callers. | AI2’s standard API grant covers specified internal, noncommercial research and educational uses. Public displays have attribution requirements. Other uses, including commercial use, require an expanded license. [API access](https://www.semanticscholar.org/product/api) · [API license](https://api.semanticscholar.org/license/) | Header authentication and offset search · blocked / pending |
| Unpaywall · `https://api.unpaywall.org/v2/{doi}` | DOI lookup. Requires `ATHENA_LITERATURE_EMAIL` as the `email` query parameter. No API key. | Up to 100,000 calls/day. Unpaywall recommends the database snapshot for larger volumes. | The service terms govern access to the database. Check the license of the particular OA copy before reusing its text. [API](https://unpaywall.org/api) · [Service terms](https://unpaywall.org/legal/terms-of-service) | Single DOI response · blocked / pending |
| arXiv · `https://export.arxiv.org/api/query` | Public Atom query. No key or email required. | One request every 3 seconds and one connection at a time across machines under the caller’s control. | Descriptive metadata is CC0. Each e-print has its own distribution license. [API manual](https://info.arxiv.org/help/api/user-manual.html) · [API terms and limits](https://info.arxiv.org/help/api/tou.html) | Offset search, Atom feed · blocked / pending |

## Verification

**Blocked** means the TCP fixture exists but this run stopped at the first listener bind. The sandbox denied `127.0.0.1:0` before any provider exchange. **Pending** means the opt-in external smoke test was skipped for every provider. Reading official documentation does not exercise the Athena client.

The loopback test checks request paths, encoded parameters, credentials, a simulated HTTP 429 retry, response digests, pagination where supported, cache reuse and project-scoped evidence. The separate offline test exercised missing credentials and pre-cancelled requests. The external smoke test uses all seven official services and requires all four host variables in the table. [Integration tests](../../crates/athena-research/tests/live_literature_integration.rs) · [Client](../../crates/athena-research/src/intelligence/live.rs)

To run the fixture on a machine that permits local sockets:

```sh
cargo test --locked -p athena-research --test live_literature_integration
```

To exercise the external endpoints with configured credentials:

```sh
cargo test --locked -p athena-research --test live_literature_integration live_external_network_provider_smoke -- --ignored --exact
```
