// Executed only by the hidden demo in CodexSwitch.exe --smoke-test.
(async () => {
  const check = value => { if (!value) throw new Error('Demo check failed'); };
  check(preview && document.querySelectorAll('.row').length === 3);
  check(document.querySelectorAll('.hero [data-reset]').length === 2);
  const name = document.querySelector('.row .who').textContent;
  document.querySelector('.row [data-act="switch"]').click();
  check(dialog.open && $('launch').checked);
  dialog.querySelector('[data-act="activate"]').click();
  await new Promise(resolve => setTimeout(resolve, 600));
  check(!dialog.open && document.querySelector('.hero .who').textContent === name);
  document.querySelector('[data-act="add"]').click();
  check(dialog.open && dialog.querySelector('[data-act="login"]'));
  window.ipc.postMessage('passed');
})().catch(() => window.ipc.postMessage('failed'));
