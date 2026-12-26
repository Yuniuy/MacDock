# Code signing policy / 代码签名政策

**Status · 2026-12-24** — Proposed policy for [Yuniuy/MacDock](https://github.com/Yuniuy/MacDock). No production certificate or provider approval is claimed. The local candidate is unsigned. No workflow publishes a release. The upstream MIT copyright remains in [LICENSE](../LICENSE). Bundled fonts have separate OFL notices.

## If Windows blocks launch / 遇到系统拦截

Keep security controls enabled. Do not add exclusions or restore a quarantined binary. Stop and report the exact product/message, Windows build, file name, release tag and SHA-256. Do not share private paths, full logs, account names or screenshots showing conversations. Wait for a verified signed build.

保留系统防护，停止启动被阻止的程序。请勿添加排除项、导入陌生证书或恢复被隔离的程序。记录拦截产品、原文、Windows 版本、文件名、发行版和 SHA-256，反馈前遮盖账号、路径和聊天内容。没有数字签名页时可用下列只读命令复核。

```powershell
Get-MpComputerStatus | Select-Object SmartAppControlState, AntivirusEnabled
Get-FileHash -Algorithm SHA256 -LiteralPath .\macdock.exe
Get-AuthenticodeSignature -LiteralPath .\macdock.exe | Format-List Status,StatusMessage,SignerCertificate,TimeStamperCertificate
```

| What appeared / 表现 | How to distinguish / 判断方式 |
|---|---|
| [Smart App Control](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) | Windows 11 cloud trust and signing decision. Uncertain reputation plus no trusted signature can block execution. 有效签名改善可信度，不保证所有机器放行。 |
| [SmartScreen](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) | Download and publisher reputation. A new signed file can still prompt. 普通消费者端没有手工积累信誉或保证消除提示的通道。 |
| [Defender Antivirus](https://learn.microsoft.com/en-us/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-antivirus/) | Real-time scanning, behavioral and heuristic detections. Check Protection History for the exact threat or PUA name. 需区分病毒、潜在不需要的应用和单纯信誉未知。 |

In Event Viewer, check Applications and Services Logs → Microsoft → Windows → CodeIntegrity → Operational at the reported time. Correlate the policy name, executable and activity ID. 3077 is enforcement, 3076 is audit only, 3089 supplies signature data. Other App Control policies can also produce these events. “Unknown publisher” alone does not identify SAC. See [Microsoft's SAC tests](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/test-your-app-with-smart-app-control).

## Verified release evidence / 已核验样本

The archived [v49.7](https://github.com/Yuniuy/MacDock/releases/tag/v49.7) ZIP matches the GitHub asset digest **bd4bad99cb7e4a715cb99d2c529182daaa28342599f9131e6142c050eaabfb39**. Authenticode inspection of its four executable/script entries returned `NotSigned`.

| File | SHA-256 |
|---|---|
| macdock.exe | 6f18c53fb070b36359fbfa7c0dfc3f3db05e470d26d6525c2d50c6740d92af5b |
| IconTool.exe | d124f77246d99b918e6adba3d5e6354b64b4c465b58f39454c32f748a7608357 |
| scripts/Build-IconTool.ps1 | 361d3d9966250b729cd11259d7412d89b4739e898c24e08031a2d8efc95ed03f |
| scripts/Set-DockIcon.ps1 | 934205a3289caef290776c70639635412fb618abdc6267ac775aaefda8a333e2 |

There is no separate updater EXE, DLL or driver. v49.7 launches embedded PowerShell through Windows PowerShell. VERSIONINFO and ZIP digests do not supply a publisher signature. This fork had no registered Actions workflows at inspection time. The local Windows 11 build 26300 reported SAC **Off** and antivirus enabled. This is a plausible cause, not a reproduction on the reporter's machine.

## SignPath Foundation eligibility / 免费签名资格

[Requirements](https://signpath.org/terms) · [Application](https://signpath.org/apply) · [GitHub integration](https://docs.signpath.io/trusted-build-systems/github) · [Artifact restrictions](https://docs.signpath.io/artifact-configuration/examples)

- MIT, public source, public binaries, documentation and active maintenance support an application. Verify all dependencies, bundled assets, font redistribution, system change notices, privacy and uninstall behavior before applying. No team MFA or reviewer identity has been verified.
- The GitHub fork shares commit `22c6498d3637e7d3de081573e7df2db1c25d77f4` with upstream v0.8.4. The Foundation's modified-upstream rule also asks for signed upstream releases and a normally signed base branch. Upstream [v0.8.4](https://github.com/GodrezJr2/MacDock/actions/runs/50028800906) and [v0.8.5](https://github.com/GodrezJr2/MacDock/actions/runs/50472001529) both skipped all signing steps. A workflow file does not establish eligibility. Independent checks of the v0.8.4 and v0.8.5 EXEs matched the GitHub asset digests and both returned NotSigned. The maintainer also reported a matching checksum and no signature for v0.8.3. Signing integration is on hold pending eligibility confirmation. Do not activate the draft workflow or purchase a certificate.
- **当前不能认定已满足免费证书条件。** 先向基金会如实说明分支与差异，询问是否认可独立维护的分支，或须先等上游发布签名版本。不要使用上游凭据、隐去来源或重签上游二进制。仅免费订阅不等于免费证书。只有获批后才添加基金会要求的署名并准确说明证书发布者。
- Proposed maintainer, reviewer of outside contributions and signing approver: [Yuniuy](https://github.com/Yuniuy), pending account owner confirmation and provider acceptance. Require MFA on GitHub and SignPath and review all upstream changes. Every signing request needs explicit human approval. Grant only submitter access to CI. If the provider requires a separate reviewer, appoint a real person before enabling.
- Privacy and removal: local configuration, usage reminders and optional usage panels remain on the PC except for enabled network features. See [data flows](../README.md) including weather, account quota and GitHub release checks. Review first-run disclosures before enrollment. Disable launch at sign-in, quit normally to restore the Windows taskbar, then remove the portable folder. Back up preferences before separately removing the local configuration. 不要将配置、日志、令牌或私人文件交给签名服务。
- [Microsoft Store MSIX](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options) is a separate no-certificate-purchase option after certification. It does not sign the portable GitHub EXEs. Store packaging requires validating shell integration, writable locations and Store-managed updates. A conventional installer in the Store still requires publisher signing. Paid Artifact Signing or a CA certificate requires separate eligibility, budget and authorization. GitHub attestations alone do not replace Windows Authenticode.

## Approval and build procedure / 操作流程

1. Confirm eligibility and MFA, team roles, third-party rights and privacy notices. Provide the public repository, MIT license, upstream link, signed-base question and release examples. Ask if the two-stage signed PowerShell + PE design is accepted. Do not submit personal information in issues.
2. If approved, create a project bound to this repository, protected branch `codex/v49.2` and [this exact workflow](../.github/workflows/sign-candidate.yml). Require protected reviews for workflow, signing scripts, dependencies and release code. Trust only GitHub-hosted builds. Configure a production policy named `release-signing` with manual approval, SHA-256 and trusted timestamping. Import [macdock-scripts](../signing/scripts.xml) and [macdock-programs](../signing/programs.xml). Restrict the version parameter to the reviewed release. Validate XML against the provider before activating.
3. Protect GitHub environment `production-signing` with branch restrictions and reviewer approval. Store the submitter token as environment secret `SIGNPATH_API_TOKEN`. Set variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG` and `MACDOCK_CERT_SHA256` (64 hex characters, SHA-256 of the DER production leaf from an independent provider channel, not the package digest). Do not store a private key in GitHub. Only then set repository variable `MACDOCK_SIGNING_ENABLED=true`. The local workflow is disabled until explicitly installed and configured. It has no release permission.
4. Manually dispatch from the reviewed commit. Check run/commit, approvals and digests in SignPath twice. Sign the combined updater and optional scripts first. Embed the exact signed updater bytes into the GNU x64 build, then sign both final EXEs. The script is opened with normal Windows PowerShell file policy, never retried unsigned. App Control or organizational PowerShell policies can still block it. See [PowerShell policy behavior](https://learn.microsoft.com/en-us/powershell/scripting/security/app-control/how-app-control-works). The optional build tools remain developer tools. Rebuilding IconTool loses its release signature.
5. Both binaries must carry MacDock and the same four-part version. Verify Windows trust, timestamp, pinned signer, input/output correspondence, 16-entry ZIP and legacy updater extraction. Sign before compression, hash last. Publish only the **inner** ZIP and SHA256SUMS.txt after separate authorization. Never repackage a signed candidate, overwrite published v49.7, or treat the outer Actions artifact as the download. Public Actions artifacts may be visible to logged-in readers.
6. Before release, test on an isolated clean Windows 11 SAC **On** machine. Download through the normal browser, extract normally, launch both EXEs, exercise manual update check, cancel, install, failure rollback, restart and taskbar restoration. Test an upgrade from v49.7 on a device allowed to run that build. Independently test Windows 10 22H2. Check policy events and hashes again after installation. Stop on any block, missing timestamp or unsupported certificate. [Microsoft signing guidance](https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control)
7. The signed updater pins the production leaf. Renewals require a reviewed transition **before** expiration, or a separately verified manual reinstall when the leaf changes. The first legacy-to-signed upgrade trusts GitHub's digest, not a legacy signature check. Signed builds verify both before replacement and before launch. Do not enable production until a real signed end-to-end test passes.

## Local checks / 本地检查

Run the read-only [diagnostic](../signing/diagnose.ps1) from a trusted checkout with PowerShell. It reads Windows Defender state, Code Integrity events and the four file signatures. Review its output locally. No submission is made.

```powershell
./signing/diagnose.ps1 -Folder C:\Path\To\ExtractedMacDock -Days 7
```

The offline checks below need PowerShell 7.4+, Windows PowerShell 5.1, the v49.7 tag, Git and the Windows GNU Rust toolchain. A dummy SHA-256 value is used for **negative tests only**. The generated scripts are never trusted, signed or executed as production helpers. Each stage requires a clean work folder. The packaging smoke test reads the exact v49.7 package reader, verifies its Git identity, tests a simulated download and never installs it.

```powershell
$w=Join-Path $PWD ('target/test-' + [guid]::NewGuid())
$target='x86_64-pc-windows-gnu'
cargo test --locked --target $target -- --test-threads=1
cargo build --release --locked --target $target
if ($LASTEXITCODE) {throw 'Build failed'}
New-Item -ItemType Directory "$w/programs-in"
Copy-Item "target/$target/release/macdock.exe" "$w/programs-in"
./scripts/Build-IconTool.ps1 -OutFile "$w/programs-in/IconTool.exe"
./signing/pipeline.ps1 Prepare -Work $w -Certificate ('1'*64)
./signing/pipeline.ps1 Local -Work $w
./signing/pipeline.ps1 Inspect -Work $w
./signing/test.ps1 -Work $w
```

### Eligibility inquiry / 资格预审草稿

> I maintain https://github.com/Yuniuy/MacDock, an independent MIT-licensed Windows desktop fork based on GodrezJr2/MacDock v0.8.4. We maintain our own Rust source, C# icon tool, updater and build scripts. The upstream GitHub Actions runs for v0.8.4 and v0.8.5 skipped signing. Can this project qualify in its own right under your modified-upstream requirements? If not, what upstream evidence or signed base would you require? Can your OSS policy support two manually approved requests per release, first three PowerShell scripts and then two PE files containing the same product version? No third-party executable would be submitted for signing.

## Microsoft review / 微软样本复核

Use [Microsoft Security Intelligence](https://www.microsoft.com/en-us/wdsi/filesubmission) → **Software developer** → **Smart App Control** for a verified SAC block. For an actual antivirus misclassification choose the specific Defender product and exact detection name instead. Submit only the affected original EXE (not a rebuilt version or full ZIP). Verify the digest above, complete the actual account and company fields truthfully, review retention, save the submission ID and follow the final determination. Do not invent a malware label. Review is not a permanent exception or a SmartScreen reputation grant.

请在确认拦截产品后由账号持有人选择对应产品，只上传已公开的原始样本。以下英文模板中的方括号需按用户反馈补齐。不要提交私人日志。

> I maintain the MIT-licensed Windows desktop fork Yuniuy/MacDock. A user reported a launch block on Windows 11 [build] with [protection name and state]. Message: [exact text]. The affected file is macdock.exe from https://github.com/Yuniuy/MacDock/releases/tag/v49.7, SHA-256 6f18c53fb070b36359fbfa7c0dfc3f3db05e470d26d6525c2d50c6740d92af5b. This release is unsigned. It provides a dock, desktop panels, window animations, taskbar visibility controls and an optional GitHub update check using Windows PowerShell. Please review this specific file and explain any classification or policy issue. [Redacted event details, if available.]
