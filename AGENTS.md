<!-- OPENWIKI:START -->

## OpenWiki

Consult OpenWiki when the user asks for it, when unfamiliar architecture or dependency
behavior affects the task, or when source inspection leaves an important question open.
Retrieve only the pages or sections that answer the question.

- When the retrieval tools are available, use `openwiki_search` to find relevant content and
  `openwiki_read` to read the relevant pages or sections. If search returns
  `workspace_required`, ask the user which listed workspace to use and retry with its ID.
- If the tools are unavailable or the repository wiki is absent from the workspace, use
  [OpenWiki Quickstart](openwiki/quickstart.md) to find the relevant local pages.
- Verify current implementation behavior against source code and tests.

To update the wiki, change the source that owns the claim, run
`openwiki code --update --print`, and review the generated diff against that source.
Edit generated pages directly only for explicit curation or correction.
No recurring OpenWiki automation is authorized.

<!-- OPENWIKI:END -->

## Local macOS installations

- For every local install or update, follow the [release signing and notarization
  steps](scripts/release/package-macos.sh) without publishing a release. Keep
  `box.acg.rsnap` and the release team's Developer ID Application identity.
  Use Apple Development or ad hoc signatures only for staged builds.
- Before replacing Rsnap, verify the new app against the previous release's
  designated requirement. Verify the stapled Apple notarization ticket and
  Gatekeeper acceptance. If a step fails, keep the installed app in place.
- Run `--verify-local-install` on the installed app through Launch Services
  (`open -ng` with `--stdout`). If Screen Recording was already granted, confirm
  `Screen Recording: true`. If access is lost, investigate the signature and
  bundle identity. Do not reset permissions or ask the user to grant access again.
