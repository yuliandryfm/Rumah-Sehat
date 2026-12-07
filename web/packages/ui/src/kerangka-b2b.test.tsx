import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useRef, useState } from "react";
import { afterEach, describe, expect, test, vi } from "vitest";
import {
  BrandLogo,
  BrandWatermark,
  Button,
  ChevronCell,
  ChevronHeader,
  ClickableRow,
  DataTable,
  Dialog,
  EmptyState,
  Icon,
  JALUR_IKON,
  JALUR_LOGO,
  PageHeader,
  RadioCard,
  RadioCardGroup,
  StatTile,
  StatusBadge,
  Stepper,
  TwoLineCell,
  statusLangkah,
} from "./index.ts";

afterEach(cleanup);

const folder = dirname(fileURLToPath(import.meta.url));
const akarRepo = join(folder, "../../../..");
const uiCss = readFileSync(join(folder, "ui.css"), "utf8");

describe("Icon", () => {
  test("tanpa label → dekoratif (aria-hidden, tidak dapat difokus), warna currentColor, viewBox Material Symbols", () => {
    const { container } = render(<Icon name="home" />);
    const svg = container.querySelector("svg");
    expect(svg?.getAttribute("aria-hidden")).toBe("true");
    expect(svg?.getAttribute("focusable")).toBe("false");
    expect(svg?.getAttribute("fill")).toBe("currentColor");
    expect(svg?.getAttribute("viewBox")).toBe("0 -960 960 960");
    expect(svg?.querySelector("path")?.getAttribute("d")).toBe(JALUR_IKON.home);
  });

  test("dengan label → role img berlabel, tidak aria-hidden", () => {
    render(<Icon name="close" label="Tutup" />);
    const ikon = screen.getByRole("img", { name: "Tutup" });
    expect(ikon.hasAttribute("aria-hidden")).toBe(false);
  });

  test("lisensi Apache-2.0 Material Symbols ada di samping berkas ikon", () => {
    expect(readFileSync(join(folder, "LICENSE-material-symbols-apache-2.0.txt"), "utf8")).toContain("Apache License");
    expect(readFileSync(join(folder, "Icon.tsx"), "utf8")).toContain("LICENSE-material-symbols-apache-2.0.txt");
  });
});

describe("Logo dan watermark", () => {
  test("jalur logo sama persis dengan berkas resmi docs/design/aset/logo-ruang-sehat.svg", () => {
    const svg = readFileSync(join(akarRepo, "docs/design/aset/logo-ruang-sehat.svg"), "utf8");
    const d = [...svg.matchAll(/\sd="([^"]+)"/g)].map((m) => m[1]);
    expect(d).toEqual([JALUR_LOGO.rumah, JALUR_LOGO.daun, JALUR_LOGO.urat]);
  });

  test("BrandLogo dekoratif dengan tiga jalur berwarna", () => {
    const { container } = render(<BrandLogo className="x" />);
    const svg = container.querySelector("svg");
    expect(svg?.getAttribute("aria-hidden")).toBe("true");
    expect(svg?.getAttribute("focusable")).toBe("false");
    expect(svg?.getAttribute("class")).toBe("x");
    expect(svg?.querySelectorAll("path")).toHaveLength(3);
  });

  test("watermark: aria-hidden, tanpa teks atau elemen fokus, siluet dua jalur", () => {
    const { container } = render(<BrandWatermark />);
    const wm = container.querySelector("[data-watermark]");
    expect(wm?.getAttribute("aria-hidden")).toBe("true");
    expect(wm?.textContent).toBe("");
    expect(wm?.querySelectorAll("a, button, [tabindex]")).toHaveLength(0);
    expect(wm?.querySelectorAll("path")).toHaveLength(2);
  });

  test("watermark CSS: fixed, pointer-events none, di belakang isi, opasitas dari token, disembunyikan saat dicetak", () => {
    const aturan = /\.rs-watermark \{([^}]*)\}/.exec(uiCss)?.[1] ?? "";
    expect(aturan).toContain("position: fixed;");
    expect(aturan).toContain("pointer-events: none;");
    expect(aturan).toContain("z-index: 0;");
    expect(aturan).toContain("opacity: var(--watermark-opacity);");
    expect(uiCss).toMatch(/@media print \{\s*\.rs-watermark \{\s*display: none;/);
  });
});

describe("PageHeader", () => {
  test("satu h1 dengan id, deskripsi, badge, dan aksi", () => {
    render(<PageHeader title="Pesanan" titleId="j" description="Pantau pesanan." badge={<span>B</span>} actions={<a href="/katalog">Buat pesanan</a>} />);
    const h1 = screen.getByRole("heading", { level: 1, name: "Pesanan" });
    expect(h1.id).toBe("j");
    expect(h1.hasAttribute("tabindex")).toBe(false);
    expect(screen.getByText("Pantau pesanan.")).toBeDefined();
    expect(screen.getByRole("link", { name: "Buat pesanan" })).toBeDefined();
    expect(screen.getAllByRole("heading")).toHaveLength(1);
  });

  test("titleFocusable → tabindex -1 dan ref menunjuk h1; tanpa deskripsi/aksi tidak ada wadah kosong", () => {
    function Uji() {
      const ref = useRef<HTMLHeadingElement>(null);
      return (
        <>
          <PageHeader title="Ringkasan" titleRef={ref} titleFocusable />
          <button type="button" onClick={() => ref.current?.focus()}>
            fokus
          </button>
        </>
      );
    }
    const { container } = render(<Uji />);
    fireEvent.click(screen.getByRole("button", { name: "fokus" }));
    expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1 }));
    expect(container.querySelector(".rs-page-header__deskripsi")).toBeNull();
    expect(container.querySelector(".rs-page-header__aksi")).toBeNull();
  });
});

describe("DataTable", () => {
  test("caption tersembunyi bawaan tetap menjadi nama tabel; sel dua baris dan kolom angka", () => {
    render(
      <DataTable caption="Pesanan perusahaan">
        <thead>
          <tr>
            <th scope="col">Paket dan rekanan</th>
            <th scope="col" className="rs-dt__num">
              Peserta
            </th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <td>
              <TwoLineCell primary="MCU" secondary="Klinik A" />
            </td>
            <td className="rs-dt__num">42</td>
          </tr>
        </tbody>
      </DataTable>,
    );
    const tabel = screen.getByRole("table", { name: "Pesanan perusahaan" });
    expect(tabel.querySelector("caption")?.className).toBe("rs-sr-only");
    expect(within(tabel).getByText("Klinik A").className).toBe("rs-dt__sub");
    expect(tabel.closest(".rs-dt-wrap--panel")).not.toBeNull();
  });

  test("captionVisible dan framed=false", () => {
    render(
      <DataTable caption="Rincian" captionVisible framed={false}>
        <tbody>
          <tr>
            <td>x</td>
          </tr>
        </tbody>
      </DataTable>,
    );
    const tabel = screen.getByRole("table", { name: "Rincian" });
    expect(tabel.querySelector("caption")?.className).toBe("rs-dt__caption");
    expect(tabel.closest(".rs-dt-wrap--panel")).toBeNull();
  });

  test("CSS DG §4: kepala bg-neutral, hover baris bg-neutral, angka rata kanan tabular", () => {
    expect(uiCss).toMatch(/\.rs-dt thead th \{[^}]*background: var\(--c-bg-neutral\);/);
    expect(uiCss).toMatch(/\.rs-dt tbody tr:hover > \* \{[^}]*background: var\(--c-bg-neutral\);/);
    expect(uiCss).toMatch(/\.rs-dt \.rs-dt__num \{[^}]*text-align: right;[^}]*font-variant-numeric: tabular-nums;/);
  });
});

describe("ClickableRow (baris dapat diklik ke detail)", () => {
  const tabel = (onTautan: () => void, onTombol: () => void = () => undefined) =>
    render(
      <DataTable caption="Pesanan">
        <thead>
          <tr>
            <th scope="col">Paket</th>
            <th scope="col">Lokasi</th>
            <th scope="col">Aksi</th>
            <ChevronHeader />
          </tr>
        </thead>
        <tbody>
          <ClickableRow>
            <td>
              <a
                href="/pesanan/1"
                data-row-link=""
                onClick={(e) => {
                  e.preventDefault();
                  onTautan();
                }}
              >
                MCU
              </a>
            </td>
            <td>Di rekanan</td>
            <td>
              <button type="button" onClick={onTombol}>
                Lain
              </button>
            </td>
            <ChevronCell />
          </ClickableRow>
        </tbody>
      </DataTable>,
    );

  test("klik area kosong baris meneruskan satu klik ke tautan utama; klik tautan sendiri tidak ganda", () => {
    const tautan = vi.fn();
    tabel(tautan);
    fireEvent.click(screen.getByText("Di rekanan"));
    expect(tautan).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("link", { name: "MCU" }));
    expect(tautan).toHaveBeenCalledTimes(2);
  });

  test("negatif: tombol bersarang, tombol pengubah (Ctrl/Cmd/Shift), tombol tengah, dan pilihan teks tidak menavigasi", () => {
    const tautan = vi.fn();
    const tombol = vi.fn();
    tabel(tautan, tombol);
    fireEvent.click(screen.getByRole("button", { name: "Lain" }));
    expect(tombol).toHaveBeenCalledTimes(1);
    const sel = screen.getByText("Di rekanan");
    fireEvent.click(sel, { ctrlKey: true });
    fireEvent.click(sel, { metaKey: true });
    fireEvent.click(sel, { shiftKey: true });
    fireEvent.click(sel, { button: 1 });
    const pilihan = vi.spyOn(window, "getSelection").mockReturnValue({
      isCollapsed: false,
      anchorNode: sel.firstChild,
      toString: () => "rekanan",
    } as unknown as Selection);
    fireEvent.click(sel);
    pilihan.mockRestore();
    expect(tautan).not.toHaveBeenCalled();
  });

  test("baris bukan tautan kedua: tanpa role/tabindex; chevron dekoratif; kepala kolom chevron punya teks pembaca layar", () => {
    tabel(() => undefined);
    const baris = screen.getAllByRole("row")[1];
    expect(baris?.getAttribute("role")).toBeNull();
    expect(baris?.hasAttribute("tabindex")).toBe(false);
    expect(baris?.className).toContain("rs-dt__baris-klik");
    expect(screen.getAllByRole("link")).toHaveLength(1);
    expect(screen.getByRole("columnheader", { name: "Buka detail" })).toBeDefined();
    expect(baris?.querySelector(".rs-dt__chevron svg")?.getAttribute("aria-hidden")).toBe("true");
    expect(uiCss).toMatch(/\.rs-dt tr\.rs-dt__baris-klik \{[^}]*cursor: pointer;/);
  });

  test("CSS kaki tabel uang: baris 40px tanpa garis antarbaris, baris total bergaris dan tebal 700", () => {
    expect(uiCss).toMatch(/\.rs-dt tfoot td \{[^}]*height: 40px;[^}]*border-top: 0;/);
    expect(uiCss).toMatch(/\.rs-dt tr\.rs-dt__total > \* \{[^}]*border-top: 1px solid var\(--c-border-divider\);[^}]*font-weight: 700;/);
  });
});

describe("StatusBadge", () => {
  test("simbol + teks; dengan keterangan baris kedua", () => {
    const { container } = render(<StatusBadge tone="warning" label="Terbit" detail="Jatuh tempo 21 Des 2026" />);
    expect(container.querySelector(".rs-badge--warning")?.textContent).toBe("!Terbit");
    expect(screen.getByText("Jatuh tempo 21 Des 2026").className).toBe("rs-status__detail");
  });

  test("tanpa keterangan → badge saja", () => {
    const { container } = render(<StatusBadge tone="success" label="Lunas" />);
    expect(container.querySelector(".rs-status")).toBeNull();
    expect(container.querySelector(".rs-badge--success")?.textContent).toBe("✓Lunas");
  });
});

describe("EmptyState", () => {
  test("DG §5.2: region berjudul h2, ikon dekoratif di lingkaran, satu kalimat, satu aksi", () => {
    render(<EmptyState title="Belum ada pesanan" description="Pesanan akan tampil di sini." action={<a href="/katalog">Lihat katalog</a>} />);
    const region = screen.getByRole("region", { name: "Belum ada pesanan" });
    expect(within(region).getByRole("heading", { level: 2 }).textContent).toBe("Belum ada pesanan");
    expect(region.querySelector(".rs-empty__ikon svg")?.getAttribute("aria-hidden")).toBe("true");
    expect(within(region).getByRole("link", { name: "Lihat katalog" })).toBeDefined();
  });

  test("headingLevel 3 dan titleId khusus", () => {
    render(<EmptyState title="Kosong" headingLevel={3} titleId="k" />);
    expect(screen.getByRole("heading", { level: 3, name: "Kosong" }).id).toBe("k");
  });
});

describe("StatTile", () => {
  test("label, nilai, keterangan, kaki", () => {
    render(<StatTile label="Menunggu pembayaran" value="3" detail="invoice" footer={<a href="/tagihan">Lihat</a>} icon="request_quote" />);
    expect(screen.getByText("Menunggu pembayaran")).toBeDefined();
    expect(screen.getByText("3").className).toBe("rs-stat__nilai");
    expect(screen.getByRole("link", { name: "Lihat" })).toBeDefined();
  });
});

describe("Stepper", () => {
  test("statusLangkah: selesai/sekarang/berikutnya, indeks dibatasi, jumlah 0 kosong", () => {
    expect(statusLangkah(4, 1)).toEqual(["selesai", "sekarang", "berikutnya", "berikutnya"]);
    expect(statusLangkah(3, -5)).toEqual(["sekarang", "berikutnya", "berikutnya"]);
    expect(statusLangkah(3, 99)).toEqual(["selesai", "selesai", "sekarang"]);
    expect(statusLangkah(3, Number.NaN)).toEqual(["sekarang", "berikutnya", "berikutnya"]);
    expect(statusLangkah(0, 0)).toEqual([]);
  });

  test("render: daftar berlabel, satu aria-current=step, status juga sebagai teks (A1), centang untuk selesai", () => {
    render(<Stepper steps={["Paket", "Lokasi", "Peserta", "Konfirmasi"]} current={2} label="Langkah pesanan" />);
    const daftar = screen.getByRole("list", { name: "Langkah pesanan" });
    const butir = within(daftar).getAllByRole("listitem");
    expect(butir).toHaveLength(4);
    expect(butir.map((b) => b.getAttribute("aria-current"))).toEqual([null, null, "step", null]);
    expect(butir[0]?.textContent).toContain("langkah 1 dari 4, selesai");
    expect(butir[2]?.textContent).toContain("langkah 3 dari 4, langkah sekarang");
    expect(butir[3]?.textContent).toContain("langkah 4 dari 4, belum");
    expect(butir[0]?.querySelector(".rs-stepper__penanda svg")).not.toBeNull();
    expect(butir[3]?.querySelector(".rs-stepper__penanda")?.textContent).toBe("4");
  });
});

describe("RadioCard", () => {
  function Grup({ error }: { error?: string }) {
    const [nilai, setNilai] = useState("a");
    return (
      <RadioCardGroup legend="Lokasi pelaksanaan" {...(error === undefined ? {} : { error })}>
        <RadioCard name="l" value="a" title="Di rekanan" description="Klinik A, Jakarta" checked={nilai === "a"} onChange={() => { setNilai("a"); }} />
        <RadioCard name="l" value="b" title="Di kantor perusahaan (on-site)" checked={nilai === "b"} onChange={() => { setNilai("b"); }} />
      </RadioCardGroup>
    );
  }

  test("nama = judul saja; keterangan sebagai deskripsi; grup berjudul; pilihan berpindah", () => {
    render(<Grup />);
    const grup = screen.getByRole("group", { name: "Lokasi pelaksanaan" });
    const a = within(grup).getByRole("radio", { name: "Di rekanan" });
    const b = within(grup).getByRole("radio", { name: "Di kantor perusahaan (on-site)" });
    expect(document.getElementById(a.getAttribute("aria-describedby") ?? "")?.textContent).toBe("Klinik A, Jakarta");
    expect(b.hasAttribute("aria-describedby")).toBe(false);
    expect((a as HTMLInputElement).checked).toBe(true);
    fireEvent.click(b);
    expect((b as HTMLInputElement).checked).toBe(true);
    expect((a as HTMLInputElement).checked).toBe(false);
  });

  test("galat grup: teks dengan ikon, role alert, dihubungkan ke fieldset", () => {
    render(<Grup error="Pilih lokasi pelaksanaan." />);
    const grup = screen.getByRole("group", { name: "Lokasi pelaksanaan" });
    const galat = screen.getByRole("alert");
    expect(galat.textContent).toContain("Pilih lokasi pelaksanaan.");
    expect(grup.getAttribute("aria-describedby")).toBe(galat.id);
  });

  test("CSS terpilih: batas 2 px primary (bukan warna teks primary, K4)", () => {
    expect(uiCss).toMatch(/\.rs-radio-card:has\(\.rs-radio-card__input:checked\) \{[^}]*border: 2px solid var\(--c-primary\);/);
  });
});

describe("Dialog", () => {
  function Uji({ onClose = vi.fn(), dismissible = true, role }: { onClose?: () => void; dismissible?: boolean; role?: "dialog" | "alertdialog" }) {
    const [buka, setBuka] = useState(false);
    return (
      <>
        <button type="button" onClick={() => { setBuka(true); }}>
          Buka
        </button>
        <Dialog
          open={buka}
          title="Nonaktifkan Budi?"
          description={<p>Budi tidak dapat masuk lagi.</p>}
          dismissible={dismissible}
          {...(role === undefined ? {} : { role })}
          onClose={() => {
            onClose();
            setBuka(false);
          }}
          actions={
            <>
              <Button variant="secondary" onClick={() => { setBuka(false); }}>
                Batal
              </Button>
              <Button variant="destructive">Nonaktifkan</Button>
            </>
          }
        />
      </>
    );
  }

  test("tertutup → tidak dirender", () => {
    render(<Uji />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  test("dibuka → modal berlabel dan berdeskripsi, fokus pindah ke dialog; ditutup → fokus kembali ke pemicu", () => {
    render(<Uji role="alertdialog" />);
    const pemicu = screen.getByRole("button", { name: "Buka" });
    pemicu.focus();
    fireEvent.click(pemicu);
    const dlg = screen.getByRole("alertdialog", { name: "Nonaktifkan Budi?" });
    expect(dlg.getAttribute("aria-modal")).toBe("true");
    expect(document.getElementById(dlg.getAttribute("aria-describedby") ?? "")?.textContent).toBe("Budi tidak dapat masuk lagi.");
    expect(document.activeElement).toBe(dlg);
    fireEvent.click(within(dlg).getByRole("button", { name: "Batal" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(document.activeElement).toBe(pemicu);
  });

  test("Escape menutup bila dismissible; diabaikan bila tidak (permintaan berjalan)", () => {
    const tutup = vi.fn();
    render(<Uji onClose={tutup} />);
    fireEvent.click(screen.getByRole("button", { name: "Buka" }));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(tutup).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
    cleanup();
    const tutup2 = vi.fn();
    render(<Uji onClose={tutup2} dismissible={false} />);
    fireEvent.click(screen.getByRole("button", { name: "Buka" }));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(tutup2).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeDefined();
  });

  test("portal (KEPUTUSAN-1486): lapisan dialog anak langsung body, di luar konteks tumpukan pemanggil; isi lain inert selama terbuka", () => {
    // Pemanggil di dalam kerangka dengan konteks tumpukan sendiri (seperti `.kp-app > .kp-main { z-index: 1 }`).
    const { container } = render(
      <div className="kp-main" style={{ position: "relative", zIndex: 1 }}>
        <Uji />
      </div>,
    );
    const pemicu = screen.getByRole("button", { name: "Buka" });
    pemicu.focus();
    fireEvent.click(pemicu);
    const dlg = screen.getByRole("dialog");
    const lapisan = dlg.parentElement;
    expect(lapisan?.className).toBe("rs-dialog__scrim");
    expect(lapisan?.parentElement).toBe(document.body);
    expect(dlg.closest(".kp-main")).toBeNull();
    expect(container.contains(dlg)).toBe(false);
    // Isi halaman (termasuk kepala dan navigasi) tidak dapat diklik atau difokus selama modal terbuka.
    expect(container.hasAttribute("inert")).toBe(true);
    expect(lapisan?.hasAttribute("inert")).toBe(false);
    fireEvent.click(within(dlg).getByRole("button", { name: "Batal" }));
    expect(container.hasAttribute("inert")).toBe(false);
    expect(document.activeElement).toBe(pemicu);
  });

  test("Tab berputar di dalam dialog (terakhir → pertama, Shift+Tab pertama → terakhir)", () => {
    render(<Uji />);
    fireEvent.click(screen.getByRole("button", { name: "Buka" }));
    const dlg = screen.getByRole("dialog");
    const batal = within(dlg).getByRole("button", { name: "Batal" });
    const aksi = within(dlg).getByRole("button", { name: "Nonaktifkan" });
    aksi.focus();
    fireEvent.keyDown(dlg, { key: "Tab" });
    expect(document.activeElement).toBe(batal);
    fireEvent.keyDown(dlg, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(aksi);
  });
});
