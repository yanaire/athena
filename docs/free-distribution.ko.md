# 무료 배포 경로와 서명 자격

**확인일: 2026-12-04.** 무료 배포는 서명 자격을 자동으로 만들지 않는다. 아래 제도는 신청과 발급기관의 승인이 필요한 경로이며, Athena가 현재 자격을 얻었거나 서명됐다는 뜻이 아니다.

## Apple Developer Program 수수료 면제

Apple은 법적 실체인 비영리단체, 공인 교육기관, 정부기관에 한해 수수료 면제를 신청받는다. 개인, 개인사업자, 1인 사업체는 대상이 아니다. 유료 앱 계약을 유지하거나 앱에서 디지털 상품·서비스를 판매하는 조직도 요건을 충족하지 못한다. Apple이 신청을 심사하며, 승인 뒤에도 매년 자격을 다시 확인해야 한다. 따라서 오픈소스 프로젝트라는 사실만으로 면제를 받을 수 없고, Athena 소유자나 운영자의 조직 자격을 확인해야 한다. [Apple 수수료 면제 요건](https://developer.apple.com/help/account/membership/fee-waivers)

Developer ID 인증서는 Apple Developer Program 또는 Enterprise Program 회원에게 발급된다. Apple 문서상 인증서 생성 권한은 팀 Account Holder에 있다. Developer ID 서명과 공증을 사용하는 배포 경로에서는 해당 인증서로 서명한 앱을 Apple 공증 서비스에 제출한다. Athena v0.5.0 무료 프리뷰는 ad hoc 서명으로 배포하므로 이 경로의 회원 가입·인증서 발급·공증이 릴리스 요건에 들어가지 않는다. 수수료 면제가 승인되더라도 인증서 발급과 공증 승인이 보장되는 것은 아니다. [Developer ID 인증서](https://developer.apple.com/help/account/certificates/create-developer-id-certificates) · [macOS 소프트웨어 공증](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)

## Windows 오픈소스 서명 지원

[SignPath Foundation 자격 정책](https://signpath.org/terms)은 OSI 승인 라이선스, 상업적 이중 라이선스 없음, 독점 구성요소 없음, 활발히 유지·관리되고 이미 배포된 프로젝트, 다운로드 페이지의 기능 설명 등을 요구한다. Foundation 인증서는 프로젝트가 아니라 SignPath Foundation 명의로 발급되며, 프로젝트 자체의 소스와 빌드 스크립트로 만든 바이너리만 서명할 수 있다. 팀은 MFA, 기여자 변경 검토, 서명 승인 역할 및 웹사이트의 공개 서명 정책을 마련해야 한다. 빌드 출처를 검증할 수 있어야 하고 각 릴리스 서명에 수동 승인이 필요하다. 신청·승인 전에는 Athena의 자격이나 서명을 가정하지 않는다.

2026년 12월 4일 GitHub에서 확인한 Athena 저장소는 공개 상태이며 자체 코드 라이선스는 Apache-2.0이다. 그러나 이것만으로 Foundation 조건을 충족한다고 볼 수 없다. 배포물 SBOM에는 여러 제3자 라이선스가 있고, 기존 릴리스 기록은 UI·아트 권리, 전체 제3자 고지, 배포 범위를 아직 검토 대상으로 남긴다. 해당 배포 버전의 모든 구성요소와 리소스가 허용 라이선스이며 독점 코드가 아님을 입증하고, 실제 서명 대상 바이너리가 공개 소스와 빌드 스크립트에서 검증 가능하게 생성되는지 확인해야 한다. 따라서 저장소 공개 여부와 Athena 자체의 Apache-2.0 선언만으로는 신청 적격성을 확정할 수 없다. [저장소 라이선스](../LICENSE) · [현재 제한사항](known-limitations.md) · [배포물 SBOM 및 권리 검토](release/v0.2.0-security-license-clearance.md)

## 현재 배포 상태와 유지할 경계

현재 릴리스 경로는 개발자 프리뷰다. macOS 빌드는 ad hoc 서명이고 Apple 공증이 없으며, Windows 설치 파일은 `NotSigned`다. 사용자는 Gatekeeper, 격리(quarantine), SmartScreen 및 Smart App Control을 끄지 않아야 한다. 배포 전에 실제 설치 경고와 서명 상태를 기록해야 한다. [배포 안내](desktop-distribution.md) · [릴리스 체크리스트](release-checklist.md) · [현재 제한사항](known-limitations.md)

릴리스 채널의 기존 검증을 그대로 적용한다. 스테이징은 선택한 `main` 커밋의 성공한 Verify 실행 및 동일 시도의 두 플랫폼 설치물 영수증을 요구하고, 설치물 크기와 SHA-256을 다시 확인해 `SHA256SUMS.txt`와 `release-manifest.json`을 만든다. 공개 작업은 `publish_preview` 선택, Native-only 영수증, 같은 스테이징 실행 산출물, `desktop-release` 환경을 요구한다. npm은 공식 GitHub Release 파일이 공개된 뒤 권한이 확인된 계정 또는 Trusted Publishing을 통해 `preview` 태그로 배포한다. Homebrew에는 같은 DMG의 SHA-256을 담은 Cask를 공식 Tap에 게시한다. 각 경로는 실제 공개 설치 및 실행 확인을 마친 뒤 별도로 안내한다. [스테이징·공개 워크플로](../.github/workflows/stage-desktop-release.yml) · [배포 채널 절차](desktop-distribution.md)

이 문서는 서명 자격을 얻기 위한 증빙 목록을 대신하지 않는다. 소유자는 Apple 면제를 검토하려면 조직의 법적 지위, 유료 앱 계약 및 앱 내 디지털 판매 여부를 확인하고 Apple에 직접 신청해야 한다. SignPath를 검토하려면 라이선스와 모든 번들 구성요소, 유지보수 및 기존 공개 릴리스, 저장소·빌드 소유권, MFA·검토·승인 담당자, 개인정보 안내와 공개 서명 정책을 증명한 뒤 재단의 판단을 받아야 한다. 어느 경로든 승인 전에는 현재의 미서명 또는 ad hoc 배포 상태를 정직하게 표시하고, 설치 경고나 서명·공증·채널 검증을 우회하지 않는다.
