# Domain Docs

How the engineering skills should consume this repo's domain documentation when exploring the codebase.

## Before exploring, read these

- **`docs/GLOSSARY.md`**: canonical Ubiquitous Language for this repo.
- **`docs/adrs/`**: read ADRs that touch the area you're about to work in (`docs/adrs/README.md` indexes all ADRs).

If any of these files don't exist, **proceed silently**. Don't flag their absence; don't suggest creating them upfront.

## File structure

Single-context repo:

```text
/
├── AGENTS.md
├── MEMORY.md
└── docs/
    ├── GLOSSARY.md
    ├── CONSTITUTION.md
    ├── ARCHITECTURE.md
    ├── specs/
    └── adrs/
        ├── README.md
        ├── ADR-001-trait-based-di-and-pure-core.md
        └── ...
```

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `docs/GLOSSARY.md`. Don't drift to synonyms the glossary explicitly avoids.

If the concept you need isn't in the glossary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap (note it to add to `docs/GLOSSARY.md`).

## Flag ADR conflicts

If your output contradicts an existing ADR, surface it explicitly rather than silently overriding:

> _Contradicts ADR-005 (single `ApiCameraClient` factory), but worth reopening because…_
