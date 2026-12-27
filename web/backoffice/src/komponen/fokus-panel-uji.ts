import { vi } from "vitest";
import { MEDIA_PANEL_DI_BAWAH } from "./useFokusPanelDetail.ts";

/**
 * Lingkungan uji untuk standar panel detail antrean (TD-2501, `useFokusPanelDetail`): jsdom tidak punya `matchMedia`
 * maupun `scrollIntoView`, jadi keduanya dipasang di sini. `ponsel`: lebar kisi satu kolom (panel di bawah tabel);
 * `kurangiGerak`: `prefers-reduced-motion: reduce`. Kembalikan mata-mata gulir dan fungsi pembersih.
 */
export function pasangLayar(o: { readonly ponsel: boolean; readonly kurangiGerak?: boolean }) {
  const asliMedia = Object.getOwnPropertyDescriptor(window, "matchMedia");
  const asliGulir = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");
  const gulir = vi.fn();
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (media: string) => ({
      media,
      matches: media === MEDIA_PANEL_DI_BAWAH ? o.ponsel : media === "(prefers-reduced-motion: reduce)" ? o.kurangiGerak === true : false,
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });
  Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, writable: true, value: gulir });
  const pulihkan = () => {
    if (asliMedia === undefined) Reflect.deleteProperty(window, "matchMedia");
    else Object.defineProperty(window, "matchMedia", asliMedia);
    if (asliGulir === undefined) Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    else Object.defineProperty(Element.prototype, "scrollIntoView", asliGulir);
  };
  return { gulir, pulihkan };
}
