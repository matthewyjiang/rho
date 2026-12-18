'use strict';
const $ = selector => document.querySelector(selector);
const all = selector => [...document.querySelectorAll(selector)];
const theme = $('#theme');
function mode(dark) {
  document.documentElement.classList.toggle('dark', dark);
  theme.title = dark ? 'Switch to light theme' : 'Switch to dark theme';
  theme.setAttribute('aria-label',theme.title);
}
mode(matchMedia('(prefers-color-scheme: dark)').matches);
theme.onclick = () => mode(!document.documentElement.classList.contains('dark'));
const turns = all('section');
const links = all('nav a');
const select = $('#turns');
links.forEach((link, index) => select.add(new Option(link.textContent, turns[index].id)));
select.disabled = !links.length;
select.onchange = () => {
  const turn = document.getElementById(select.value);
  turn.focus({preventScroll:true});
  turn.scrollIntoView();
};
function position() {
  const index = turns.findLastIndex(section => section.getBoundingClientRect().top <= innerHeight * .35);
  const active = scrollY + innerHeight >= document.documentElement.scrollHeight - 1 ? turns.length-1 : Math.max(index,0);
  links.forEach((a,i) => i === active ? a.setAttribute('aria-current','location') : a.removeAttribute('aria-current'));
  select.selectedIndex = active;
}
addEventListener('scroll',position);
addEventListener('resize',position);
position();
const input = $('.find input');
const [prev,next] = all('.find button');
let results = [], count = 0, active = 0, revealed;
function textNodes(block) {
  const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
  const nodes = [];
  for (let node; node = walker.nextNode();) {
    if (!node.parentElement.closest('button, annotation')) nodes.push(node);
  }
  return nodes;
}
function step(delta) {
  for (const mark of all('mark.current')) {
    const parent = mark.parentNode;
    mark.replaceWith(mark.textContent);
    parent.normalize();
  }
  prev.disabled = next.disabled = !count;
  active = count ? (active + delta + count) % count : 0;
  const hit = results.find(result => result.end > active);
  const fold = hit?.block.closest('details');
  if (revealed && revealed !== fold) {
    revealed.open = false;
    revealed = null;
  }
  if (!hit) {
    $('output').textContent = input.value.trim() ? 'No matches' : '';
    return;
  }
  if (fold && !fold.open) {
    fold.open = true;
    revealed = fold;
  }
  // A tool can contain thousands of matches. Mark only the selected one.
  const from = hit.offsets[active - hit.first];
  const to = from + input.value.trim().length;
  let offset = 0;
  for (const node of textNodes(hit.block)) {
    const start = Math.max(0, from - offset);
    const end = Math.min(node.length, to - offset);
    offset += node.length;
    if (start < end) {
      const part = node.splitText(start);
      part.splitText(end - start);
      const mark = document.createElement('mark');
      mark.className = 'current';
      part.replaceWith(mark);
      mark.append(part);
    }
    if (offset >= to) break;
  }
  $('mark.current')?.scrollIntoView({block:'center'});
  $('output').textContent = `${active+1} / ${count}`;
}
function find() {
  results = [];
  count = 0;
  active = 0;
  const q = input.value.trim();
  if (q) {
    const pattern = new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
    for (const block of all('main [data-search]')) {
      const text = textNodes(block).map(node=>node.data).join('');
      const offsets = Array.from(text.matchAll(pattern), match=>match.index);
      if (offsets.length) {
        const first = count;
        count += offsets.length;
        results.push({block, first, end:count, offsets});
      }
    }
  }
  step(0);
}
document.addEventListener('click', e=>{
  if (revealed && e.target.closest('summary')?.parentElement === revealed) revealed = null;
});
input.oninput = find;
prev.onclick = () => step(-1);
next.onclick = () => step(1);
addEventListener('keydown',e=>{
  if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === '/' && e.target !== input && e.target !== select) {
    e.preventDefault(); input.focus(); input.select();
  } else if (e.key === 'Enter' && e.target === input) {
    e.preventDefault(); step(e.shiftKey?-1:1);
  } else if (e.key === 'Escape' && e.target.closest('.find')) {
    e.preventDefault(); input.value=''; find(); input.blur();
  }
});
for (const block of all('.reply pre > code, .payload pre > code')) {
  const snippet = document.createElement('div');
  snippet.className = 'snippet';
  const header = document.createElement('div');
  header.textContent = block.className.replace(/^language-/, '');
  const button = document.createElement('button');
  button.className = 'copyCode';
  const label = document.createElement('span');
  label.setAttribute('aria-live', 'polite');
  label.textContent = 'Copy';
  button.append(label);
  header.append(button);
  const pre = block.parentElement;
  pre.replaceWith(snippet);
  snippet.append(header, pre);
  let reset;
  button.onclick = async () => {
    clearTimeout(reset);
    try {
      await navigator.clipboard.writeText(block.textContent);
      label.textContent = 'Copied';
    } catch {
      getSelection().selectAllChildren(block);
      label.textContent = 'Selected · Copy manually';
    }
    reset = setTimeout(()=>label.textContent='Copy', 3000);
  };
}
