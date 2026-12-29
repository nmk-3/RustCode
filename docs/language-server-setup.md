# Built-in language support

RustCode includes rx-lsp in the application. No language server setup dialog,
additional download, external launcher or project runtime is needed for
its code intelligence. Enable or restart it from the Run menu.

The server starts when a supported file is opened in a trusted workspace,
reads source for bounded static analysis, and retires when no longer
needed. It does not execute project code, build scripts, macros or regular
expressions and does not communicate over the network. Workspace trust
still matters because Git hooks and filters may run in trusted projects.

See the [supported file types and limits](../README.md#built-in-language-support).
Existing external language-server installation directories are not deleted or
used automatically. Installing a compiler or interpreter to build and run
projects remains a separate task.
