const sha256 = /^[a-f0-9]{64}$/;

export function releaseInstaller(manifest, requested, platform) {
  const installer = manifest?.installers?.[platform.key];
  const evidence = manifest?.distributionEvidence;
  if (manifest?.schemaVersion !== 1 || manifest.version !== requested || manifest.tag !== 'v' + requested
    || manifest.runtimeProfile !== 'native-only' || typeof manifest.sourceCommit !== 'string'
    || !/^[a-f0-9]{40}$/.test(manifest.sourceCommit)
    || !['SBOM.spdx.json', 'THIRD_PARTY_NOTICES.md', 'SOURCE_OFFER.md']
      .every(name => typeof evidence?.[name] === 'string' && sha256.test(evidence[name]))
    || installer?.filename !== platform.filename || installer.target !== platform.target
    || typeof installer.sha256 !== 'string' || !sha256.test(installer.sha256) || !Number.isSafeInteger(installer.bytes)
    || installer.bytes <= 0 || installer.bytes > 2_000_000_000) {
    throw new Error('The release manifest cannot verify a native-only installer for this platform and version.');
  }
  return installer;
}
