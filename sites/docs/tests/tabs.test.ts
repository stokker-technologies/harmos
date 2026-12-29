// Harmos — SPDX-License-Identifier: Apache-2.0
// Prove Which Code Blocks Become Language Tabs.

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Root } from "mdast";
import { remarkTabs } from "../src/tabs.ts";

interface Element {
  type: string;
  lang?: string;
  data?: { hProperties?: Record<string, string> };
  children?: Element[];
}

function render(...languages: string[]): Element[] {
  const tree = { type: "root", children: languages.map((lang) => ({ type: "code", lang, value: lang })) } as Root;
  remarkTabs()()(tree);
  return tree.children as unknown as Element[];
}

function labels(group: Element): (string | undefined)[] {
  return (group.children ?? []).slice(1).map((panel) => panel.children?.[0]?.lang);
}

test("adjacent blocks in different SDK languages become one group in tab order", () => {
  const blocks = render("cpp", "rust", "python");
  assert.equal(blocks.length, 1);
  assert.deepEqual(labels(blocks[0]), ["rust", "python", "cpp"]);
});

test("the first block also shows for a language the group lacks", () => {
  const [group] = render("python", "csharp");
  assert.equal(group.children?.[1]?.data?.hProperties?.["data-for"], "python rust cpp");
});

test("a lone block, another language and a repeated language stay outside a group", () => {
  assert.deepEqual(
    render("rust", "toml", "rust", "rust").map((block) => block.lang),
    ["rust", "toml", "rust", "rust"],
  );
});
