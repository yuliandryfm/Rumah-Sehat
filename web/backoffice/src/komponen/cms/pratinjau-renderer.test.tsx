import { gambarDiizinkan, Markdown, tautanDiizinkan } from "@rs/konten-aman";
import { ATRIBUT_BOLEH, IMG, PAYLOAD_GAMBAR, PAYLOAD_HTML, PAYLOAD_TAUTAN, TAG_BOLEH } from "@rs/konten-aman/uji";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";
import { isiPratinjau } from "../../lib/cms/pratinjau.ts";

afterEach(cleanup);

/** Isi pratinjau sebagai DOM (jsdom) untuk diperiksa; skrip tidak pernah dijalankan oleh `innerHTML`. */
function domPratinjau(markdown: string): HTMLElement {
  const wadah = document.createElement("div");
  wadah.innerHTML = isiPratinjau(markdown);
  return wadah;
}

/** Invarian yang sama dengan test renderer situs: hanya tag/atribut daftar izin, tautan dan gambar lolos aturan. */
function periksaAman(wadah: HTMLElement) {
  for (const el of wadah.querySelectorAll("*")) {
    // `span[data-gambar]`: penanda gambar pratinjau dari kode (bukan dari konten); selain itu daftar izin situs.
    const penanda = el.tagName === "SPAN" && el.hasAttribute("data-gambar");
    expect(TAG_BOLEH.has(el.tagName) || penanda, `tag ${el.tagName}: ${wadah.innerHTML}`).toBe(true);
    for (const a of el.getAttributeNames()) expect(ATRIBUT_BOLEH.has(a) || (penanda && a === "data-gambar"), `atribut ${a}: ${wadah.innerHTML}`).toBe(true);
  }
  for (const a of wadah.querySelectorAll("a")) expect(tautanDiizinkan(a.getAttribute("href") ?? ""), a.outerHTML).toBe(true);
  expect(wadah.querySelector("img"), "pratinjau tidak memuat berkas gambar").toBeNull();
}

describe("pratinjau backoffice memakai aturan render aman situs (US-1802 AC7, TD-25)", () => {
  test.each(PAYLOAD_HTML)("HTML mentah tidak pernah menjadi elemen di pratinjau: %s", (payload) => {
    const wadah = domPratinjau(payload);
    periksaAman(wadah);
    expect(wadah.querySelector("script, iframe, style, svg, math, object, embed, form, input, details")).toBeNull();
  });

  test.each(PAYLOAD_TAUTAN)("tautan di luar daftar izin tidak menjadi <a> berbahaya di pratinjau: %j", (payload) => {
    const wadah = domPratinjau(payload);
    periksaAman(wadah);
    expect(wadah.innerHTML).not.toMatch(/href="\s*(?:javascript|data|vbscript|file|http):/i);
  });

  test.each(PAYLOAD_GAMBAR)("gambar di luar endpoint publik atau tanpa alt tidak muncul di pratinjau: %j", (payload) => {
    const wadah = domPratinjau(payload);
    periksaAman(wadah);
    expect(wadah.querySelector("[data-gambar]")).toBeNull();
  });

  test("gambar yang lolos daftar izin tampil sebagai penanda berteks alternatif (sama dengan situs yang memuatnya)", () => {
    const md = `![Foto klinik](${IMG})`;
    expect(gambarDiizinkan(IMG)).toBe(true);
    const wadah = domPratinjau(md);
    const penanda = wadah.querySelector("[data-gambar]");
    expect(penanda?.tagName).toBe("SPAN");
    expect(penanda?.textContent).toBe("[Gambar: Foto klinik]");
    // Tidak ada paragraf bersarang (markup sah): penanda berada langsung di dalam <p> isi.
    expect(penanda?.parentElement?.tagName).toBe("P");
    expect(wadah.querySelector("p p")).toBeNull();
    // Situs dengan isi yang sama memuat gambar tersebut: keputusan saring keduanya sama.
    const { container } = render(<Markdown teks={md} />);
    expect(container.querySelector("img")?.getAttribute("alt")).toBe("Foto klinik");
  });

  test("tanpa gambar, keluaran pratinjau identik dengan keluaran renderer situs untuk semua payload", () => {
    const isi = [
      "# Siapa kami\n\n## Bagian\n\nTeks **tebal**, *miring*, `kode`.\n\n- [Layanan](/layanan)\n- [Mitra](https://example.com/mitra)\n\n> kutipan",
      ...PAYLOAD_HTML,
      ...PAYLOAD_TAUTAN,
    ];
    for (const md of isi) {
      const { container, unmount } = render(<Markdown teks={md} />);
      expect(domPratinjau(md).innerHTML, md).toBe(container.innerHTML);
      unmount();
    }
  });
});
