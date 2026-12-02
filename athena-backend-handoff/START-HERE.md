# Athena 백엔드 인계

현재 Athena 데스크톱은 Tauri와 Rust Native Engine으로 실행합니다. 개발 환경과 설치 방법은 [개발 가이드](../docs/development.md)와 [설치 가이드](../docs/installation.ko.md)를 참고하세요.

## 기존 UI 확인 명령

저장소 루트에서 아래 명령을 실행합니다. 계약 검사는 Node와 LinkeDOM을 사용하며, 브라우저 검사는 Chromium에서 번들에 포함된 UI와 제어된 Tauri 명령 응답을 확인합니다.

```sh
python3 athena-backend-handoff/athena-codex-ui/build.py --check-native
node scripts/native-desktop-types.mjs --check
cd athena-backend-handoff/athena-codex-ui
npm --prefix qa ci --ignore-scripts --no-audit --no-fund
(cd qa && npx --no-install playwright install chromium)
npm --prefix qa test
npm --prefix qa run test:browser
```

실제 모델 연동과 로컬 데스크톱 실행은 설치한 앱에서 별도로 확인합니다.

## 초기 인계 자료

[초기 인계서](athena-backend-handoff.md), [계약 보완 목록](CONTRACT-GAPS.md), [당시 완료 기준](ACCEPTANCE.md), [SDK 출처](SDK-SOURCES.md)는 이전 호스트를 대상으로 작성했습니다. [기준선 해시](BASELINE.json)와 [재현 기록](handoff-audit.json)은 당시 파일과 검증 내용을 기록한 자료입니다.
