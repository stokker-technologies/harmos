// Show a Column's Number on Hover or Focus, and Load Download Counts From GitHub.

const tip = document.getElementById("tip");

for (const mark of document.querySelectorAll("[data-tip]")) {
  const show = () => {
    const box = mark.getBoundingClientRect();
    tip.textContent = mark.dataset.tip;
    tip.hidden = false;
    tip.style.left = `${Math.max(8, Math.min(box.left, innerWidth - tip.offsetWidth - 8))}px`;
    tip.style.top = `${Math.max(8, box.top - tip.offsetHeight - 4)}px`;
  };
  const hide = () => {
    tip.hidden = true;
  };
  mark.addEventListener("pointerenter", show);
  mark.addEventListener("pointerleave", hide);
  mark.addEventListener("focus", show);
  mark.addEventListener("blur", hide);
}

const isProduct = (name) => !/(sha256|checksum|\.sig$|\.minisig$|\.asc$|\.json$)/i.test(name);

for (const place of document.querySelectorAll("[data-repository]")) {
  load(place).catch(() => {
    place.textContent = "GitHub did not answer. Reload the page to try again.";
  });
}

async function load(place) {
  const releases = [];
  for (let page = 1; ; page += 1) {
    const address = `https://api.github.com/repos/${place.dataset.repository}/releases?per_page=100&page=${page}`;
    const response = await fetch(address, { credentials: "omit" });
    if (!response.ok) throw new Error(`GitHub answered ${response.status}`);
    const batch = await response.json();
    releases.push(...batch);
    if (batch.length < 100) break;
  }
  const count = (release) =>
    release.assets.filter((asset) => isProduct(asset.name)).reduce((sum, asset) => sum + asset.download_count, 0);
  const total = releases.reduce((sum, release) => sum + count(release), 0);
  const latest = releases.find((release) => !release.prerelease && !release.draft);
  place.textContent = latest
    ? `${total} in total, ${count(latest)} of them for ${latest.tag_name}.`
    : `${total} in total.`;
}
