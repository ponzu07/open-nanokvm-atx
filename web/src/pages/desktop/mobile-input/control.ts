let inputElement: HTMLTextAreaElement | null = null;

export function setMobileInputElement(element: HTMLTextAreaElement | null) {
  inputElement = element;
}

// Opens the phone keyboard. Call it straight from a tap, or the phone will not show the keyboard.
export function openMobileInput() {
  inputElement?.focus();
}

export function closeMobileInput() {
  inputElement?.blur();
}
