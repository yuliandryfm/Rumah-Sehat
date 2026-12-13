import { describe, expect, test } from "vitest";
import { dokumenPratinjau, isiPratinjau } from "../../lib/cms/pratinjau.ts";

// Dipindah dari lib/cms/cms.test.ts (lingkungan node) karena `isiPratinjau` kini merender di DOM (TD-662).
const PAYLOAD_XSS = [
  "<script>alert(1)</script>",
  '"><img src=x onerror=alert(1)>',
  "[klik](javascript:alert(1))",
  "<iframe srcdoc='<script>top.location=1</script>'></iframe>",
  "</pre><script>fetch('/bff/backoffice/v1/contents')</script>",
];

describe("dokumen pratinjau (renderer situs, markup dari DOM inert)", () => {
  test.each(PAYLOAD_XSS)("payload XSS dalam isi tidak menjadi markup aktif (renderer situs): %s", (p) => {
    const doc = dokumenPratinjau("Judul", isiPratinjau(p));
    // Tidak ada tag aktif dari payload; HTML mentah tampil sebagai teks ter-escape, tautan javascript: bukan <a>.
    expect(doc.match(/<script|<img|<iframe|<a /gi)).toBeNull();
    expect(doc).not.toMatch(/javascript:alert\(1\)"/);
  });

  test("isi dirender sebagai Markdown oleh renderer yang sama dengan situs (US-1802 AC7)", () => {
    const doc = dokumenPratinjau("Judul", isiPratinjau("## Bagian\n\nTeks **tebal** dan [tautan](https://example.com)."));
    expect(doc).toContain('<div class="situs-md"><h2>Bagian</h2>');
    expect(doc).toContain("<strong>tebal</strong>");
    expect(doc).toContain('<a href="https://example.com" rel="noopener noreferrer">tautan</a>');
    expect(doc).not.toContain("<pre>");
  });

  test("teks dan atribut di-escape oleh serialisasi DOM (setara renderToStaticMarkup)", () => {
    const html = isiPratinjau('Kutip " & <b>tebal</b> [a](https://example.com/?q="x"&r=<y>)');
    expect(html).toContain("&amp; &lt;b&gt;tebal&lt;/b&gt;");
    expect(html).not.toMatch(/<b>/);
    const a = new DOMParser().parseFromString(html, "text/html").querySelector("a");
    expect(a?.getAttributeNames()).toEqual(["href", "rel"]);
  });

  test("tidak menyentuh dokumen halaman: markup dibuat di dokumen inert (tanpa elemen tertinggal di body)", () => {
    const sebelum = document.body.innerHTML;
    isiPratinjau("# Judul\n\n![gambar](/v1/public/content/images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b)");
    expect(document.body.innerHTML).toBe(sebelum);
  });
});
