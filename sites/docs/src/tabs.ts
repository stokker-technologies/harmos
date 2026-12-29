// Harmos — SPDX-License-Identifier: Apache-2.0
// Show Adjacent Code Blocks in Different SDK Languages as Tabs That Switch Together.

import { readFileSync } from "node:fs";
import type { Code, Root, RootContent } from "mdast";

/** The SDK Languages by Their Fence Name, in Tab Order. */
const LANGUAGES: Record<string, string> = { rust: "Rust", python: "Python", csharp: "C#", cpp: "C++" };

/** The Head Script That Selects the Reader's Language Before the First Paint; `initial` Is the Language of a First Visit. */
export function tabsScript(initial: string): string {
  const source = readFileSync(new URL("./tabs-client.js", import.meta.url), "utf-8");
  return `(${source.slice(source.indexOf("function"))})(${JSON.stringify(initial)});`;
}

/** Group Every Run of Code Blocks That Names Each Language Once; a Lone Block Stays as It Is. */
export function remarkTabs() {
  return () => (tree: Root) => {
    let groups = 0;
    const grouped: RootContent[] = [];
    let run: Code[] = [];
    const flush = () => {
      if (run.length < 2) {
        grouped.push(...run);
      } else {
        grouped.push(group(run, ++groups));
      }
      run = [];
    };
    for (const node of tree.children) {
      const language = node.type === "code" ? (node.lang ?? "") : "";
      if (node.type !== "code" || !(language in LANGUAGES)) {
        flush();
        grouped.push(node);
        continue;
      }
      if (run.some((block) => block.lang === language)) {
        flush();
      }
      run.push(node);
    }
    flush();
    tree.children = grouped;
  };
}

function group(blocks: Code[], number: number): RootContent {
  const order = Object.keys(LANGUAGES);
  const sorted = [...blocks].sort((left, right) => order.indexOf(left.lang ?? "") - order.indexOf(right.lang ?? ""));
  const present = sorted.map((block) => block.lang ?? "");
  // The First Block Stands in for a Language the Group Lacks.
  const absent = order.filter((language) => !present.includes(language));
  const shown = (language: string) => (language === present[0] ? [language, ...absent] : [language]).join(" ");
  const tabs = present.map((language) =>
    element(
      "button",
      {
        type: "button",
        role: "tab",
        id: `sdk-${number}-${language}`,
        "aria-controls": `sdk-${number}-${language}-panel`,
        "data-sdk": language,
        "data-for": shown(language),
      },
      [{ type: "text", value: LANGUAGES[language] }],
    ),
  );
  const panels = sorted.map((block, index) =>
    element(
      "div",
      {
        role: "tabpanel",
        id: `sdk-${number}-${present[index]}-panel`,
        "aria-labelledby": `sdk-${number}-${present[index]}`,
        "data-for": shown(present[index]),
      },
      [block],
    ),
  );
  return element("div", { class: "sdk-tabs" }, [element("div", { role: "tablist", "aria-label": "Language" }, tabs), ...panels]);
}

function element(name: string, properties: Record<string, string>, children: unknown[]): RootContent {
  return { type: "paragraph", data: { hName: name, hProperties: properties }, children } as RootContent;
}
