// Copy buttons: any `[data-copy]` button copies its attribute's text. Imported
// from the components that draw such buttons; a module runs once per page.
for (const button of document.querySelectorAll<HTMLButtonElement>('[data-copy]')) {
  button.addEventListener('click', async () => {
    await navigator.clipboard.writeText(button.dataset.copy ?? '')
    button.dataset.copied = ''
    setTimeout(() => delete button.dataset.copied, 1400)
  })
}
