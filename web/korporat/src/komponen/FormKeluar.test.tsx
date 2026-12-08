import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";
import { KUNCI_NIAT } from "../lib/pemulihan/niat.ts";
import { FormKeluar } from "./FormKeluar.tsx";

afterEach(() => {
  cleanup();
  sessionStorage.clear();
});

/** Mengirim formulir seperti peramban: event `submit` yang dapat dibatalkan; `true` bila tidak dibatalkan. */
function kirim(form: HTMLFormElement): boolean {
  return fireEvent.submit(form);
}

describe("FormKeluar: status memuat (laporan owner: keluar terasa lama tanpa umpan balik)", () => {
  test("sebelum dikirim: tombol Keluar biasa, formulir POST /auth/logout dengan csrf_token", () => {
    render(<FormKeluar csrfToken="token-uji" />);
    const tombol = screen.getByRole("button", { name: "Keluar" });
    expect(tombol.getAttribute("aria-busy")).toBeNull();
    const form = tombol.closest("form");
    expect(form?.getAttribute("method")).toBe("post");
    expect(form?.getAttribute("action")).toBe("/auth/logout");
    expect(form?.querySelector<HTMLInputElement>("input[name=csrf_token]")?.value).toBe("token-uji");
  });

  test("dikirim: niat pemulihan dihapus, tombol langsung 'Sedang keluar...' terkunci; kiriman kedua dibatalkan", () => {
    sessionStorage.setItem(KUNCI_NIAT, "niat-uji");
    render(<FormKeluar csrfToken="token-uji" />);
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    if (form === null) throw new Error("formulir tidak ada");
    expect(kirim(form)).toBe(true);
    expect(sessionStorage.getItem(KUNCI_NIAT)).toBeNull();
    const tombol = screen.getByRole("button", { name: "Sedang keluar..." });
    expect(tombol.getAttribute("aria-busy")).toBe("true");
    expect(tombol.getAttribute("aria-disabled")).toBe("true");
    expect(tombol.querySelector(".rs-spinner")).not.toBeNull();
    // Kiriman kedua (klik/Enter berulang) dibatalkan, bukan POST kedua.
    expect(kirim(form)).toBe(false);
  });

  test("halaman dipulihkan dari back-forward cache: status memuat dikembalikan ke Keluar", () => {
    render(<FormKeluar csrfToken="token-uji" />);
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    if (form === null) throw new Error("formulir tidak ada");
    kirim(form);
    expect(screen.getByRole("button", { name: "Sedang keluar..." })).toBeDefined();
    act(() => {
      const e = new Event("pageshow") as PageTransitionEvent;
      Object.defineProperty(e, "persisted", { value: true });
      window.dispatchEvent(e);
    });
    expect(screen.getByRole("button", { name: "Keluar" })).toBeDefined();
  });

  test("pageshow biasa (bukan dari cache) tidak mengubah status memuat", () => {
    render(<FormKeluar csrfToken="token-uji" />);
    const form = screen.getByRole("button", { name: "Keluar" }).closest("form");
    if (form === null) throw new Error("formulir tidak ada");
    kirim(form);
    act(() => {
      const e = new Event("pageshow") as PageTransitionEvent;
      Object.defineProperty(e, "persisted", { value: false });
      window.dispatchEvent(e);
    });
    expect(screen.getByRole("button", { name: "Sedang keluar..." })).toBeDefined();
  });
});
