'use strict';

const at = (id) => document.getElementById(id);
const dialog = at('ask');
const field = dialog.querySelector('input');
const yes = at('ask-yes');
const state = at('ask-state');

// How often a deletion with very many files goes on by itself.
const MOST_ROUNDS = 100;

let asked = null;
let isRunning = false;
let hasTried = false;

function say(text, hasFailed = false) {
  state.textContent = text;
  state.classList.toggle('failed', hasFailed);
}

function refresh() {
  yes.disabled = isRunning || !(asked.goes || field.value === asked.name);
  field.disabled = isRunning;
  at('ask-no').disabled = isRunning;
}

function ask(button) {
  const { name, holds, goes } = button.dataset;
  asked = { name, goes: goes === 'true' };
  at('ask-title').textContent = asked.goes ? `Finish deleting ${name}?` : `Delete ${name}?`;
  at('ask-text').textContent = asked.goes
    ? `Its clients go back to Stable or Beta. What is left is deleted now: ${holds}.`
    : `This deletes ${holds}. Its clients go back to Stable or Beta. It cannot be undone.`;
  at('ask-name').hidden = asked.goes;
  const label = at('ask-name').querySelector('span');
  const shown = document.createElement('b');
  shown.textContent = name;
  label.replaceChildren('Type ', shown, ' to confirm');
  yes.textContent = asked.goes ? 'Finish' : 'Delete';
  field.value = '';
  say('');
  refresh();
  dialog.showModal();
  (asked.goes ? yes : field).focus();
}

// Deletes the feature. Returns what went wrong, or nothing.
async function remove(name) {
  for (let round = 0; round < MOST_ROUNDS; round += 1) {
    let answer;
    try {
      // Where the sign-in has run out, Access leads to its own page.
      answer = await fetch(`/admin/channels/${name}`, { method: 'DELETE', redirect: 'manual' });
    } catch {
      return 'Depot was not reached. Try again.';
    }
    if (answer.type === 'opaqueredirect') {
      return 'Your sign-in has run out. Load the page again.';
    }
    if (answer.status !== 202) {
      const said = (await answer.text()).trim();
      return answer.ok ? '' : `${said.charAt(0).toUpperCase()}${said.slice(1)}.`;
    }
  }
  return 'There is still something left. Try again.';
}

document.addEventListener('click', (event) => {
  const button = event.target.closest('button[data-name]');
  if (button) {
    ask(button);
  }
});

field.addEventListener('input', refresh);
at('ask-no').addEventListener('click', () => dialog.close());
// A part may have gone before it failed.
dialog.addEventListener('close', () => {
  if (hasTried) {
    location.reload();
  }
});
dialog.addEventListener('cancel', (event) => {
  if (isRunning) {
    event.preventDefault();
  }
});

dialog.querySelector('form').addEventListener('submit', async (event) => {
  event.preventDefault();
  if (yes.disabled) {
    return;
  }
  isRunning = true;
  hasTried = true;
  say('Deleting…');
  refresh();
  const failure = await remove(asked.name);
  isRunning = false;
  if (failure) {
    say(failure, true);
    refresh();
    yes.focus();
    return;
  }
  location.reload();
});

at('filter')?.addEventListener('input', (event) => {
  const wanted = event.target.value.trim().toLowerCase();
  let count = 0;
  for (const row of at('features').children) {
    const name = row.querySelector('button').dataset.name;
    row.hidden = !name.includes(wanted);
    count += row.hidden ? 0 : 1;
  }
  at('none').hidden = count > 0;
});
