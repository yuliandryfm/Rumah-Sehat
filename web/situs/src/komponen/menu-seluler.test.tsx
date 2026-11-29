import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test, vi } from "vitest";
import { NAV_UTAMA } from "../navigasi.ts";
import { KerangkaSitus } from "./KerangkaSitus.tsx";
import { MenuSeluler } from "./MenuSeluler.tsx";

const jalur = vi.hoisted(() => ({ nilai: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => jalur.nilai }));

afterEach(() => {
  cleanup();
  jalur.nilai = "/";
});

const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../app/situs.css"), "utf8");

function ambilRincian(container: HTMLElement): HTMLDetailsElement {
  const d = container.querySelector("details");
  if (d === null) throw new Error("details tidak ada");
  return d;
}

function buka(rincian: HTMLDetailsElement) {
  act(() => {
    rincian.open = true;
    fireEvent(rincian, new Event("toggle"));
  });
}

describe("menu seluler (CR-045, KEPUTUSAN-511)", () => {
  test("tampil di bawah 1024 px dan tersembunyi di 1024 px ke atas (desktop tidak berubah)", () => {
    expect(css).toMatch(/^\.situs-menu \{ display: none; \}$/m);
    expect(/@media \(max-width: 1023px\) \{\n {2}\.situs-nav-baris \{ display: none; \}\n {2}\.situs-menu \{ display: block; \}/.exec(css)).not.toBeNull();
    expect(css.match(/\.situs-menu \{ display: block; \}/g)).toHaveLength(1);
  });

  test("daftar tautan sama dengan navigasi desktop (isi dan urutan) dan sasaran sentuh 44 px", () => {
    render(<KerangkaSitus>isi</KerangkaSitus>);
    const desktop = within(screen.getByRole("navigation", { name: "Utama" })).getAllByRole("link");
    const seluler = within(screen.getByRole("navigation", { name: "Menu seluler" })).getAllByRole("link");
    expect(seluler.map((a) => [a.getAttribute("href"), a.textContent])).toEqual(desktop.map((a) => [a.getAttribute("href"), a.textContent]));
    expect(seluler.map((a) => a.textContent)).toEqual(NAV_UTAMA.map((n) => n.label));
    expect(css).toMatch(/\.situs-menu__tombol \{[^}]*width: 44px; height: 44px;/);
    expect(css).toMatch(/\.situs-menu__panel a \{[^}]*min-height: 44px;/);
  });

  test("halaman aktif ditandai aria-current=page seperti desktop", () => {
    jalur.nilai = "/rekanan";
    render(<MenuSeluler urlKorporat={null} />);
    const nav = screen.getByRole("navigation", { name: "Menu seluler" });
    expect(within(nav).getAllByRole("link", { current: "page" }).map((a) => a.textContent)).toEqual(["Rekanan"]);
  });

  test("atribut aksesibilitas: label Buka menu, aria-expanded, aria-controls menunjuk panel; tanpa skrip sebaris", () => {
    const { container } = render(<MenuSeluler urlKorporat={null} />);
    const tombol = screen.getByRole("button", { name: "Buka menu" });
    expect(tombol.tagName).toBe("SUMMARY");
    expect(tombol.getAttribute("aria-expanded")).toBe("false");
    const panel = screen.getByRole("navigation", { name: "Menu seluler" });
    expect(tombol.getAttribute("aria-controls")).toBe(panel.id);
    expect(panel.id).not.toBe("");
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("details")?.hasAttribute("open")).toBe(false);
    expect(css).toMatch(/\.situs-menu__tombol:focus-visible \{ outline: none; box-shadow: var\(--focus-ring\); \}/);
    expect(css).toMatch(/\.situs-menu__panel a:focus-visible \{ outline: none; box-shadow: var\(--focus-ring\); \}/);
  });

  test("membuka mengubah label menjadi Tutup menu dan aria-expanded true", () => {
    const { container } = render(<MenuSeluler urlKorporat={null} />);
    buka(ambilRincian(container));
    expect(screen.getByRole("button", { name: "Tutup menu" }).getAttribute("aria-expanded")).toBe("true");
  });

  test("Escape menutup menu dan mengembalikan fokus ke tombol", () => {
    const { container } = render(<MenuSeluler urlKorporat={null} />);
    const rincian = ambilRincian(container);
    buka(rincian);
    const tautan = screen.getAllByRole("link")[0];
    if (tautan === undefined) throw new Error("tautan tidak ada");
    tautan.focus();
    fireEvent.keyDown(tautan, { key: "Escape" });
    expect(rincian.open).toBe(false);
    expect(document.activeElement).toBe(container.querySelector("summary"));
    expect(screen.getByRole("button", { name: "Buka menu" }).getAttribute("aria-expanded")).toBe("false");
  });

  test("Escape saat menu tertutup tidak melakukan apa-apa", () => {
    const { container } = render(<MenuSeluler urlKorporat={null} />);
    const rincian = ambilRincian(container);
    expect(fireEvent.keyDown(rincian, { key: "Escape" })).toBe(true);
    expect(rincian.open).toBe(false);
  });

  test("menutup saat mengetuk tautan dan saat jalur berubah", () => {
    const { container, rerender } = render(<MenuSeluler urlKorporat={null} />);
    const rincian = ambilRincian(container);
    buka(rincian);
    fireEvent.click(screen.getByRole("link", { name: "Layanan" }));
    expect(rincian.open).toBe(false);
    buka(rincian);
    jalur.nilai = "/kontak";
    rerender(<MenuSeluler urlKorporat={null} />);
    expect(rincian.open).toBe(false);
  });

  test("Masuk HR di panel hanya bila alamat portal valid; disembunyikan CSS di 768 px ke atas karena sudah ada di header", () => {
    const { rerender } = render(<MenuSeluler urlKorporat={null} />);
    expect(screen.queryByRole("link", { name: "Masuk HR" })).toBeNull();
    rerender(<MenuSeluler urlKorporat="https://member.contoh.test/" />);
    const masuk = screen.getByRole("link", { name: "Masuk HR" });
    expect(masuk.getAttribute("href")).toBe("https://member.contoh.test/");
    expect(masuk.getAttribute("rel")).toBe("noopener noreferrer");
    expect(css).toMatch(/^\.situs-menu__masuk \{ display: none; \}$/m);
    expect(css).toMatch(/@media \(max-width: 767px\) \{[\s\S]*?\.situs-menu__masuk \{ display: block;/);
  });
});
