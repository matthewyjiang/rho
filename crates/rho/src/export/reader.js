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
let matches = [], active = 0, revealed;
function step(delta) {
  if (!matches.length) {
    if (revealed) revealed.open = false;
    revealed = null;
    return;
  }
  matches[active].forEach(m=>m.classList.remove('current'));
  active = (active + delta + matches.length) % matches.length;
  const hit = matches[active];
  hit.forEach(m=>m.classList.add('current'));
  const fold = hit[0].closest('details');
  if (revealed && revealed !== fold) {
    revealed.open = false;
    revealed = null;
  }
  if (fold && !fold.open) {
    fold.open = true;
    revealed = fold;
  }
  hit[0].scrollIntoView({block:'center'});
  $('output').textContent = `${active+1} / ${matches.length}`;
}
function find() {
  const parents = new Set();
  for (const mark of all('mark')) {
    const parent = mark.parentNode;
    mark.replaceWith(mark.textContent);
    parents.add(parent);
  }
  for (const parent of parents) parent.normalize();
  matches = [];
  active = 0;
  const q = input.value.trim();
  const pattern = new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu');
  if (q) for (const block of all('.title h1, main time, .prompt h2, .reply > *, .notice, summary span, .payload pre')) {
    const walker = document.createTreeWalker(block,NodeFilter.SHOW_TEXT);
    const runs = [];
    let text = '';
    for (let node; node = walker.nextNode();) {
      if (node.parentElement.closest('button, annotation')) continue;
      runs.push({node, start: text.length});
      text += node.data;
    }
    let last = runs.length - 1;
    const found = [...text.matchAll(pattern)].reverse().map(({index:at, 0:match}) => {
      const parts = [];
      while (runs[last].start >= at + match.length) last--;
      for (let i = last; i >= 0; i--) {
        const {node,start} = runs[i];
        const left = Math.max(0,at-start), right = Math.min(node.length,at+match.length-start);
        if (right <= 0) break;
        if (left >= right) continue;
        const part = node.splitText(left);
        part.splitText(right-left);
        const mark = document.createElement('mark');
        part.replaceWith(mark);
        mark.append(part);
        parts.push(mark);
        if (start <= at) break;
      }
      return parts;
    });
    for (const hit of found.reverse()) matches.push(hit);
  }
  prev.disabled = next.disabled = !matches.length;
  $('output').textContent = q ? 'No matches' : '';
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
