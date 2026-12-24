/** What a field must never take as text: controls but tab and line ends, and AppKit's own codes for keys. */
const KEYS_AS_TEXT = /^[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f\uf700-\uf8ff]+$/;

/**
 * In the Mac app a key the page has no use for, such as Left at the start of a
 * field, goes on to the window, whose input context types it as a control
 * character (`app/src/keys.rs`). That is no text.
 */
export function keepKeysOutOfText() {
  document.addEventListener(
    "beforeinput",
    (e) => {
      if (e.inputType === "insertText" && e.data && KEYS_AS_TEXT.test(e.data)) e.preventDefault();
    },
    true,
  );
}
