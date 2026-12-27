"use client";

import { useEffect, useRef, type RefObject } from "react";

/**
 * Lebar tempat kisi antrean + panel detail (`.bo-verif`, backoffice.css) menjadi satu kolom: panel detail turun ke
 * bawah tabel. Harus sama dengan media query `.bo-verif { grid-template-columns: 1fr }` di backoffice.css.
 */
export const MEDIA_PANEL_DI_BAWAH = "(max-width: 767px)";
const MEDIA_KURANGI_GERAK = "(prefers-reduced-motion: reduce)";

function cocok(media: string): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia(media).matches;
}

/**
 * Standar panel detail antrean Back Office (TD-2501): saat isi panel detail selesai dimuat dan panel berada di bawah
 * tabel (ponsel dan tablet sempit), panel digulir ke awal layar dan fokus dipindah ke judul panel (h2 pertama, atau
 * panel itu sendiri bila belum ada judul, mis. galat muat), supaya staf langsung melihat detail yang baru dibuka dan
 * pembaca layar membacakan judulnya. Gulir halus kecuali `prefers-reduced-motion: reduce` (langsung lompat). Desktop
 * (panel di samping tabel) tidak berubah: tanpa gulir dan tanpa pindah fokus.
 *
 * `kunci`: penanda isi panel yang sudah siap (mis. ID permintaan setelah detail atau galatnya tiba); `null` selama
 * panel tertutup atau masih memuat. Efek berjalan setiap kali kunci berubah menjadi nilai baru, jadi memuat ulang
 * detail yang sama tanpa melewati `null` tidak menggulir ulang.
 */
export function useFokusPanelDetail<T extends HTMLElement = HTMLElement>(kunci: string | null): RefObject<T | null> {
  const ref = useRef<T | null>(null);
  useEffect(() => {
    const panel = ref.current;
    if (kunci === null || panel === null || !cocok(MEDIA_PANEL_DI_BAWAH)) return;
    const judul = panel.querySelector<HTMLElement>("h2") ?? panel;
    if (!judul.hasAttribute("tabindex")) judul.setAttribute("tabindex", "-1");
    panel.scrollIntoView({ block: "start", behavior: cocok(MEDIA_KURANGI_GERAK) ? "auto" : "smooth" });
    judul.focus({ preventScroll: true });
  }, [kunci]);
  return ref;
}
