# Privacy

Piplo starts Offline. The terminal demo and default Ask fixture use synthetic data and do not need an account, microphone, screen capture, or network. Building the source or explicitly installing models may download dependencies or weights; those commands are separate from Offline inference.

Guide reads accessibility labels and geometry for the selected window. Optional window inspection uses Screen Recording permission and a bounded local crop; it does not send an image. The voice fixture activates the microphone on request and processes bounded audio buffers locally. Raw audio and screen captures are not written to disk by these flows. Clipboard access is not used in these demos.

The optional Hybrid and Cloud routes show the destination, request text, candidate labels/IDs and scope information before a separate send approval. A voice request can include locally recognized text, not the recording. These interfaces do not upload crops. The provider receives the previewed request and handles it under its own terms. Piplo uses a provider credential from macOS Keychain and stores daily reservations, charges and verification counts in a local SQLite ledger. Do not put personal or confidential text in cloud fixture requests.

Report drafts intentionally persist at the destination you choose, with absolute links to their local sources. Teach stores named workflow steps and versions in the database you choose, not screenshots or approvals. Undo is limited to an unchanged draft and the current receipt. Removing the app does not delete reports, Teach databases, models, or Keychain entries; remove each separately if desired. See [the local uninstall checklist](docs/p08-release-verification.md).
