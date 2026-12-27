// TD-1541: komponen ringkasan `dl` tabel ringkas ponsel (KEPUTUSAN-2220) dinaikkan ke @rs/ui; markup yang dihasilkan
// harus sama dengan markup mentah yang sebelumnya ditulis tangan di web korporat (kelas yang dipakai tabel-ringkas.css).
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test } from "vitest";
import { RingkasPonsel } from "./index.ts";

afterEach(cleanup);

describe("RingkasPonsel", () => {
  test("dl berlabel: butir biasa tanpa kelas, butir penuh dan kelas tambahan pada pembungkus dan dd", () => {
    const { container } = render(
      <RingkasPonsel
        butir={[
          { label: "Status", nilai: <strong>Baru</strong> },
          { label: "Keterangan", nilai: "Email sudah dipakai", penuh: true, kelas: "kp-impor__ket" },
          { label: "Total", nilai: "Rp 1.000", kelasNilai: "kp-angka" },
        ]}
      />,
    );
    expect(container.innerHTML).toBe(
      '<dl class="rs-ringkas-ponsel">' +
        "<div><dt>Status</dt><dd><strong>Baru</strong></dd></div>" +
        '<div class="rs-ringkas-ponsel__penuh kp-impor__ket"><dt>Keterangan</dt><dd>Email sudah dipakai</dd></div>' +
        '<div><dt>Total</dt><dd class="kp-angka">Rp 1.000</dd></div>' +
        "</dl>",
    );
  });

  test("negatif: penuh false dan kelas kosong tidak menulis atribut class kosong", () => {
    const { container } = render(<RingkasPonsel butir={[{ label: "NIK", nilai: "-", penuh: false, kelas: "", kelasNilai: "" }]} />);
    expect(container.querySelector("div")?.hasAttribute("class")).toBe(false);
    expect(container.querySelector("dd")?.hasAttribute("class")).toBe(false);
  });

  test("tanpa butir: dl kosong tetap dirender (disembunyikan CSS di desktop)", () => {
    const { container } = render(<RingkasPonsel butir={[]} />);
    expect(container.innerHTML).toBe('<dl class="rs-ringkas-ponsel"></dl>');
  });
});
