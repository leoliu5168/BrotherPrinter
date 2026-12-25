// Larger letters for those who want them. Kept by the page itself; it concerns nobody else.
export type TextSize = 'normal' | 'large' | 'huge';
export const sizeCopy: Record<TextSize, string> = { normal: '標準', large: '大', huge: '特大' };
const KEY = 'text-size';

class Size {
  value = $state<TextSize>('normal');
  constructor() {
    try {
      const saved = localStorage.getItem(KEY);
      if (saved && saved in sizeCopy) this.value = saved as TextSize;
    } catch {
      // Without storage it is the normal size.
    }
    this.#apply();
  }
  set(value: TextSize) {
    this.value = value;
    this.#apply();
    try {
      localStorage.setItem(KEY, value);
    } catch {
      // Holds until the app is closed.
    }
  }
  #apply() {
    document.documentElement.dataset.size = this.value;
  }
}
export const size = new Size();
