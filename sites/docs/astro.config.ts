// Harmos — SPDX-License-Identifier: Apache-2.0
// The Guides and References of One Version, Served Under the Product's Public Path.

import { fileURLToPath } from "node:url";
import { unified } from "@astrojs/markdown-remark";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import { remarkDiagrams } from "./src/diagrams";
import { remarkGuides } from "./src/guides";
import { remarkTabs, tabsScript } from "./src/tabs";

// The Docs Task Selects the Path, Entry and Source Revision; Direct Runs Preview the Development Entry.
const root = fileURLToPath(new URL("../..", import.meta.url));
const entry = process.env.DOCS_ENTRY ?? "dev";
const base = process.env.DOCS_BASE ?? "/products/harmos/docs/";
const source = process.env.DOCS_SOURCE ?? "https://github.com/stokker-technologies/harmos/blob/dev/";

// The Addresses Pages Had Before Their Current Place, So Older Links Keep Working.
const moved = {
  "/getting-started": "getting-started/installation",
  "/examples": "getting-started/quickstart",
  "/schematic": "getting-started/quickstart",
  "/contributing": "guides/contributing",
  "/guides/access-status": "guides/host/remote-access",
  "/guides/plugin-contracts": "reference/plugin-protocol",
  "/guides/plugin-manager": "guides/host/manage-plugins",
  "/guides/storage": "guides/storage/save-and-query",
  "/sdks/rust": "guides/sdks/rust",
  "/sdks/python": "guides/sdks/python",
  "/sdks/csharp": "guides/sdks/csharp",
  "/sdks/cpp": "guides/sdks/cpp",
  "/project/architecture": "explanation/architecture",
  "/project/tooling": "reference/repository-tooling",
};
const redirects = Object.fromEntries(Object.entries(moved).map(([from, to]) => [from, `${base}${to}/`]));

export default defineConfig({
  // The Sitemap and Canonical Links Need the Full Public Address.
  site: "https://stokkertechnologies.ch",
  base,
  outDir: `../../target/docs/${entry}`,
  redirects,
  markdown: {
    processor: unified({ remarkPlugins: [remarkGuides({ root, base, source }), remarkDiagrams(), remarkTabs()] }),
  },
  integrations: [
    starlight({
      title: "Harmos",
      logo: {
        light: "../../branding/simplified-free-light-plain.svg",
        dark: "../../branding/simplified-free-dark-plain.svg",
        replacesTitle: false,
      },
      customCss: ["./src/theme.css", "./src/diagrams.css", "./src/tabs.css"],
      head: [{ tag: "script", content: tabsScript("rust") }],
      expressiveCode: {
        customizeTheme(theme) {
          theme.fg = "var(--foreground)";
          theme.colors["editor.foreground"] = "var(--foreground)";
          theme.settings = [
            { scope: ["comment", "punctuation.definition.comment"], settings: { foreground: "var(--muted-foreground)" } },
            { scope: ["keyword", "storage", "constant.language"], settings: { foreground: "var(--link)" } },
            { scope: ["string", "entity.name", "support", "constant.numeric"], settings: { foreground: "var(--foreground)" } },
          ];
          return theme;
        },
        styleOverrides: {
          borderRadius: "var(--brand-radius)",
          borderColor: "var(--border)",
          codeBackground: "var(--muted)",
          codeForeground: "var(--foreground)",
          codeSelectionBackground: "var(--input)",
          frames: {
            editorBackground: "var(--muted)",
            terminalBackground: "var(--muted)",
            editorActiveTabBackground: "var(--muted)",
            editorActiveTabForeground: "var(--foreground)",
            editorTabBarBackground: "var(--background)",
            terminalTitlebarBackground: "var(--background)",
            terminalTitlebarForeground: "var(--foreground)",
            inlineButtonForeground: "var(--foreground)",
            inlineButtonBorder: "var(--input)",
            frameBoxShadowCssValue: "none",
          },
        },
      },
      social: [{ icon: "github", label: "Source", href: "https://github.com/stokker-technologies/harmos" }],
      // Every Product Site Uses These Top Groups in This Order: Overview, Getting Started, Tutorials, Guides, Reference, Explanation, Roadmap, Changelog.
      // A Group Without Content Is Left Out.
      sidebar: [
        { label: "Overview", items: ["index"] },
        { label: "Getting Started", items: ["getting-started/installation", "getting-started/quickstart"] },
        { label: "Tutorials", items: ["tutorials/first-application", "tutorials/first-plugin"] },
        {
          label: "Guides",
          items: [
            {
              label: "Change State",
              items: ["guides/state/define-changes", "guides/state/undo-and-redo", "guides/state/recover-after-a-crash"],
            },
            {
              label: "Run Work",
              items: ["guides/work/define-an-operation", "guides/work/stream-results", "guides/work/publish-live-data"],
            },
            { label: "Store Data", items: ["guides/storage/save-and-query", "guides/storage/storage-backends"] },
            {
              label: "Build Plugins",
              items: ["guides/plugins/settings", "guides/plugins/sample-on-an-interval", "guides/plugins/webassembly"],
            },
            {
              label: "Run a Host",
              items: [
                "guides/host/host-plugins",
                "guides/host/manage-plugins",
                "guides/host/serve-clients",
                "guides/host/remote-access",
                "guides/host/status",
                "guides/host/simulate",
              ],
            },
            {
              label: "SDKs",
              items: ["guides/sdks/rust", "guides/sdks/python", "guides/sdks/csharp", "guides/sdks/cpp"],
            },
            "guides/troubleshooting",
            "guides/contributing",
          ],
        },
        {
          label: "Reference",
          items: [
            {
              label: "APIs",
              items: ["reference/rust", "reference/python", "reference/csharp", "reference/cpp"],
            },
            "reference/cargo-features",
            "reference/command-line",
            "reference/operation-policies",
            "reference/query-transforms",
            "reference/plugin-protocol",
            {
              label: "Operations",
              collapsed: true,
              items: [{ autogenerate: { directory: "../../target/docs/generated/reference/operations" } }],
            },
            { label: "Benchmarks", link: "/benchmarks/" },
            "reference/compatibility",
            "reference/glossary",
            "reference/design-rules",
            "reference/repository-tooling",
          ],
        },
        {
          label: "Explanation",
          items: [
            "explanation/how-harmos-works",
            "explanation/state-and-history",
            "explanation/operations",
            "explanation/streams",
            "explanation/storage",
            "explanation/plugins",
            "explanation/architecture",
          ],
        },
        { label: "Changelog", items: [{ label: "Releases", link: "https://github.com/stokker-technologies/harmos/releases" }] },
      ],
    }),
  ],
});
