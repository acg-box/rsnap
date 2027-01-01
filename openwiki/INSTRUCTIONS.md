# Rsnap OpenWiki Brief

## Scope

- Make `openwiki/` the only maintained repository knowledge and agent-routing surface.
- Preserve the technical record from the former `docs/` tree.
- Preserve the current authority classes and their boundaries: normative specifications,
  procedural runbooks, current-state references, accepted decisions, research provenance,
  drift evidence, and the documentation log.
- Keep the existing subject-specific pages when consolidation would lose requirements,
  commands, rationale, evidence, history, or retrieval precision.

## OpenWiki Structure

- Follow Open Knowledge Format v0.1.
- Use `openwiki/quickstart.md` as the canonical entry point for local wiki reads when
  a task needs OpenWiki context under the root `AGENTS.md` instructions.
- Keep `openwiki/index.md` as the OKF root index with `okf_version: "0.1"`.
- Keep `index.md` and `log.md` as reserved documents. Give every other generated concept
  Markdown file YAML front matter with a non-empty `type`.
- Nested `spec/`, `runbook/`, `reference/`, `decisions/`, `research/`, and `evidence/`
  sections are intentional. They preserve established claim ownership in this large corpus.
- Use stable relative Markdown links and exact repository paths.

## Authority And Maintenance

- User instructions and checked-in project policy come first. Source code, tests,
  configuration, manifests, workflows, and observed runtime behavior own current behavior.
  Specifications and runbooks own their declared contracts and procedures. OpenWiki is the
  retrieval and maintenance layer; it does not override a higher-authority source.
- Keep one canonical owner for each durable claim. Link to it instead of duplicating it.
- Follow the [project instructions](../AGENTS.md#project-knowledge). Use
  `$openwiki` through Codex MCP after source changes settle. Verify the
  generated diff against the owning sources. Codex checks for omissions
  each Sunday. Keep wiki maintenance out of GitHub workflows.
- Keep the generated setup blocks and the `@AGENTS.md` import in `CLAUDE.md`.
- Never include secrets, credentials, private user data, local environment contents, or
  machine-specific secret-routing details.

## Writing

- Write durable and executable content in English.
- Use concise technical English and preserve exact product names, identifiers, commands,
  paths, schemas, event names, units, dates, measured values, and historical claims.
- Do not silently modernize or rewrite research evidence, audit results, accepted decision
  history, or prior measurements during migration.
