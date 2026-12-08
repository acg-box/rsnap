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
