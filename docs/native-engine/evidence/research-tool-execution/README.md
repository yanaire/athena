# Research execution acceptance on Apple silicon

These examples use synthetic inputs and a local offline Ollama model (`athena-m2-emg:latest`). The product version in the candidate remains 0.3.0.

| Path | Observation |
| --- | --- |
| Desktop chat, CSV | Attached the test file through the native picker. The model selected `analyze_attached_csv` with `{}` for “평균과 결측 개수를 계산하고 결과 파일을 만들어줘”. Approved the call, opened the edition in the conversation, quit the app and reopened that same edition after launch. |
| Desktop browser | Typed a local test URL, followed its link, went back, created and switched tabs, then reloaded. Reload made a new request to the test server. The selected page displayed “Harbor measurements A17”. The chat's `current_browser_page` result and the local model's answer matched it. |
| Desktop chat, FreeCAD 26.3 | Asked “두께 3 mm의 L자 브래킷에 지름 4 mm 관통 구멍 두 개를 만들어줘” and approved the displayed geometry. The model chose a 30 mm width, 50 mm base depth and 20 mm wall above the base. A separate FreeCAD process reopened the exact FCStd and STEP editions. Both had one closed solid, 30 × 50 × 23 mm overall, 3 mm base and upright, and two Ø4 mm through-holes of depth 3 mm. |
| Registered MCP, native host test | The real local model selected a pinned loopback test server, called its arithmetic tool with 19 and received 38. The test injected the approval decision. A separate regression terminated the request after delivery and checked the persisted unknown outcome. |
| Direct engine caller | Integration tests supplied a trusted broker and temporary SQLite database. They exercised discovery, approval and denial, cancellation and deadline, single-use run ID, concurrent admission, publication and restart. |
| Team retry, simulated provider | The first run performed the pure calculation and then received an empty model response. It published no analysis edition. A same-session retry with fresh approval published one edition. |
| Physical Computer Use, separate PR #64 | The existing macOS probe discovered a synthetic window owned by the test. Its observation helper exited at `CGS_REQUIRE_INIT` before producing a frame. Physical dispatch is disabled in the macOS and Windows backends. Document editing and stopping physical input remain unverified. |

[CSV input](csv/input.csv), [saved result](csv/attachment-v050-measurements-analysis.json) and [independent check](csv/check.json) show five rows, four numeric observations, one missing value and a mean of 7.5. The model's prose in this run incorrectly suggested that the missing observation was included in the four. The saved result and an independent calculation agree on the counts.

[FCStd](cad/AthenaModel.FCStd), [STEP](cad/AthenaModel.step), [publication receipts](cad/publication-receipts.json) and [independent measurements](cad/independent-reopen.json) identify the geometry produced by the desktop chat. [Browser navigation](browser-navigation.json) records the actual native page titles and addresses. [Team retry](team-retry.json) records both run IDs and their publication outcomes.

Desktop screenshots show the [restored CSV conversation](csv-restored.png), the [live browser window](browser.png) and [CAD editions in chat](cad-result.png).
