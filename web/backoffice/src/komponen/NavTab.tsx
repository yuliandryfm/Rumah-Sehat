"use client";

import { Icon } from "@rs/ui";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useEffect, useId, useLayoutEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { labelJumlah } from "../lib/beranda/ringkas.ts";
import { BATAS_TAB_PANJANG, type ItemNav } from "../lib/navigasi.ts";
import { useAntrean, type DataAntrean } from "./PenyediaAntrean.tsx";

/** Angka di tab: jumlah persis bila ringkasan tersedia, selain itu batas bawah dari daftar; 0 atau gagal = tanpa angka. */
export function jumlahTab(href: string, d: DataAntrean): string | null {
  const dari = (r: { readonly items: readonly unknown[]; readonly hasMore: boolean; readonly total?: number } | null | undefined) =>
    r === null || r === undefined || (r.items.length === 0 && r.total === undefined) || r.total === 0 ? null : labelJumlah(r);
  switch (href) {
    case "/verifikasi":
      return dari(d.identitas);
    case "/verifikasi-perusahaan":
      return dari(d.perusahaan);
    case "/pemulihan-akses":
      return dari(d.pemulihan);
    case "/persetujuan-keuangan":
      if (d.persetujuanRingkas !== undefined) return d.persetujuanRingkas.total === 0 ? null : String(d.persetujuanRingkas.total);
      return d.persetujuan === null || d.persetujuan === undefined || d.persetujuan.length === 0 ? null : String(d.persetujuan.length);
    case "/integrasi-rekanan":
      return d.integrasi === null || d.integrasi === undefined || d.integrasi.total === 0 ? null : String(d.integrasi.total);
    default:
      return null;
  }
}

/**
 * Jumlah tab yang muat di baris (TD-658, pola "prioritas + Lainnya"). Semua muat: semua tampil tanpa tombol Lainnya.
 * Tidak muat: tab diambil berurutan selama masih ada ruang untuk tombol Lainnya; sisanya pindah ke panel Lainnya.
 * `tersedia` <= 0 berarti tata letak belum ada (render server, jsdom): semua tampil, tidak ada yang disembunyikan.
 */
export function hitungTabMuat(tersedia: number, lebarTab: readonly number[], jarak: number, lebarLainnya: number): number {
  const n = lebarTab.length;
  if (tersedia <= 0 || n === 0) return n;
  // Toleransi setengah piksel: lebar subpiksel dibulatkan berbeda antar-peramban.
  const batas = tersedia + 0.5;
  const total = lebarTab.reduce((a, b) => a + b, 0) + jarak * (n - 1);
  if (total <= batas) return n;
  let pakai = lebarLainnya;
  let muat = 0;
  for (const w of lebarTab) {
    if (pakai + w + jarak > batas) break;
    pakai += w + jarak;
    muat += 1;
  }
  return muat;
}

/** Jumlah gabungan untuk tombol Lainnya: jumlah angka di panel; "+" bila salah satunya batas bawah ("20+"). */
export function jumlahGabungan(daftar: readonly (string | null)[]): string | null {
  let total = 0;
  let lebih = false;
  for (const n of daftar) {
    if (n === null) continue;
    lebih ||= n.endsWith("+");
    total += Number.parseInt(n, 10) || 0;
  }
  return total === 0 ? null : `${String(total)}${lebih ? "+" : ""}`;
}

interface Hasil {
  readonly versi: number;
  readonly tanda: string;
  readonly muat: number;
}

/**
 * Navigasi tab di pita atas (CR-055, arah 4 hijau). Satu `<nav aria-label="Menu">` untuk desktop dan ponsel (di
 * ponsel tab pindah ke baris kedua). Halaman aktif ditandai `aria-current="page"`. Nama aksesibel selalu label lengkap
 * ditambah jumlah ("Verifikasi identitas, 12 menunggu"); label pendek hanya tampilan.
 *
 * TD-658: tab yang tidak muat satu baris (mis. Verifikator 8 tab di 1280 px) tidak lagi terpotong atau tersembunyi di
 * gulir mendatar. Setelah tata letak diukur (sebelum digambar, `useLayoutEffect`), tab sisanya pindah ke tombol
 * "Lainnya" (pola disclosure: `aria-expanded` + `aria-controls`, bukan `role="menu"`) yang membuka panel berisi tautan
 * dengan label lengkap. Urutan fokus tetap urutan menu: tab yang tampil, Lainnya, lalu tautan di panel. Escape menutup
 * panel dan mengembalikan fokus ke tombol; klik di luar, fokus keluar, dan pindah halaman juga menutup. Ukur ulang saat
 * lebar navigasi berubah, angka antrean berubah, atau font selesai dimuat. Tanpa JavaScript semua tab tetap dirender
 * (baris dapat digulir mendatar seperti sebelumnya).
 */
export function NavTab({ menu }: { menu: readonly ItemNav[] }) {
  const jalur = usePathname();
  const { data } = useAntrean();
  const aktif = (href: string) => (href === "/" ? jalur === "/" : jalur === href || jalur.startsWith(`${href}/`));
  const navRef = useRef<HTMLElement>(null);
  const lainnyaRef = useRef<HTMLDivElement>(null);
  const tombolRef = useRef<HTMLButtonElement>(null);
  const idPanel = useId();
  const [versi, setVersi] = useState(0);
  const [hasil, setHasil] = useState<Hasil | null>(null);
  const [buka, setBuka] = useState(false);
  const [fokusDalam, setFokusDalam] = useState(false);

  const jumlah = menu.map((i) => jumlahTab(i.href, data));
  const tanda = menu.map((i, k) => `${i.href}:${jumlah[k] ?? ""}`).join("|");
  // null = fase ukur: semua tab dirender di baris dan tombol Lainnya dirender tak terlihat supaya lebarnya terukur.
  // Fase ukur memindahkan tab antara baris dan panel serta menonaktifkan (inert) wadah Lainnya sesaat. Selama panel
  // terbuka atau fokus papan ketik ada di dalam navigasi, pembagian terakhir dipertahankan (angka tetap mutakhir karena
  // dirender dari `jumlah`), supaya fokus tidak jatuh ke body dan panel tidak berkedip; ukur ulang menyusul begitu
  // panel ditutup dan fokus keluar.
  const segar = hasil !== null && hasil.versi === versi && hasil.tanda === tanda;
  const muat = hasil === null ? null : segar || buka || fokusDalam ? hasil.muat : null;

  useLayoutEffect(() => {
    // Segar, atau ditahan (panel terbuka / fokus di navigasi): ukur ulang menyusul saat `muat` kembali null.
    if (muat !== null) return;
    const nav = navRef.current;
    if (nav === null) return;
    const gaya = getComputedStyle(nav);
    const tersedia = nav.clientWidth - (Number.parseFloat(gaya.paddingLeft) || 0) - (Number.parseFloat(gaya.paddingRight) || 0);
    const lebarTab = [...nav.querySelectorAll<HTMLElement>(":scope > .bo-tabs__item")].map((el) => el.getBoundingClientRect().width);
    const jarak = Number.parseFloat(gaya.columnGap) || 0;
    const lebarLainnya = lainnyaRef.current?.getBoundingClientRect().width ?? 0;
    setHasil({ versi, tanda, muat: hitungTabMuat(tersedia, lebarTab, jarak, lebarLainnya) });
  }, [muat, versi, tanda]);

  // Ukur ulang bila lebar navigasi berubah (jendela, zoom, breakpoint label pendek) atau lebar tab berubah tanpa
  // perubahan lebar navigasi (font selesai dimuat, pengaturan spasi teks pengguna). Lebar tab yang baru pertama kali
  // diamati hanya dicatat, supaya render fase ukur tidak memicu ukur ulang tanpa akhir.
  const roRef = useRef<ResizeObserver | null>(null);
  useEffect(() => {
    const nav = navRef.current;
    if (nav === null) return;
    let hidup = true;
    const ukurUlang = () => {
      if (hidup) setVersi((v) => v + 1);
    };
    const lebarTerakhir = new WeakMap<Element, number>();
    if (typeof ResizeObserver !== "undefined") {
      roRef.current = new ResizeObserver((entri) => {
        let berubah = false;
        for (const e of entri) {
          const w = Math.round(e.contentRect.width * 2) / 2;
          const lama = lebarTerakhir.get(e.target);
          lebarTerakhir.set(e.target, w);
          if (lama === undefined ? e.target === nav : lama !== w) berubah = true;
        }
        if (berubah) ukurUlang();
      });
      roRef.current.observe(nav);
    }
    // `document.fonts` tidak ada di jsdom.
    if ("fonts" in document) void document.fonts.ready.then(ukurUlang);
    return () => {
      hidup = false;
      roRef.current?.disconnect();
      roRef.current = null;
    };
  }, []);
  // Tab yang dirender berganti setiap ukur: amati elemen yang ada sekarang dan lepas elemen yang sudah keluar dari
  // baris (elemen terlepas dilaporkan selebar 0 dan akan memicu ukur ulang berulang).
  const diamatiRef = useRef(new Set<Element>());
  // Layout effect: dilepas di fase commit yang sama dengan pelepasan elemen, sebelum ResizeObserver melapor.
  useLayoutEffect(() => {
    const ro = roRef.current;
    const nav = navRef.current;
    if (ro === null || nav === null) return;
    const sekarang = new Set<Element>(nav.querySelectorAll(":scope > .bo-tabs__item"));
    for (const el of diamatiRef.current) {
      if (!sekarang.has(el)) ro.unobserve(el);
    }
    for (const el of sekarang) {
      if (!diamatiRef.current.has(el)) ro.observe(el);
    }
    diamatiRef.current = sekarang;
  });

  // Pindah halaman menutup panel.
  useEffect(() => {
    setBuka(false);
  }, [jalur]);

  // Klik atau sentuh di luar panel menutup panel.
  useEffect(() => {
    if (!buka) return;
    const diLuar = (e: PointerEvent) => {
      if (e.target instanceof Node && lainnyaRef.current?.contains(e.target) !== true) setBuka(false);
    };
    document.addEventListener("pointerdown", diLuar);
    return () => {
      document.removeEventListener("pointerdown", diLuar);
    };
  }, [buka]);

  const tampil = muat ?? menu.length;
  const sisa = menu.slice(tampil);
  const adaLainnya = muat === null || sisa.length > 0;
  const lainnyaAktif = sisa.some((i) => aktif(i.href));
  // Fase ukur: tombol Lainnya diukur dengan angka gabungan SEMUA menu (batas atas angka yang mungkin tampil di tombol).
  // Tanpa angka saat diukur, tombol yang kemudian berangka (mis. Persetujuan Keuangan pindah ke panel) lebih lebar dari
  // ruang yang disisakan dan baris tab melebarkan halaman ponsel (TD-1500: Keuangan di Umum, 395 px pada layar 390 px).
  const nLainnya = jumlahGabungan(muat === null ? jumlah : jumlah.slice(tampil));

  const tutupDenganEscape = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "Escape" || !buka) return;
    e.preventDefault();
    setBuka(false);
    tombolRef.current?.focus();
  };
  const tutupSaatFokusKeluar = (e: FocusEvent<HTMLDivElement>) => {
    if (e.relatedTarget instanceof Node && lainnyaRef.current?.contains(e.relatedTarget) === true) return;
    if (e.relatedTarget === null) return; // fokus ke luar jendela atau ke body (klik non-fokus): ditangani pointerdown
    setBuka(false);
  };

  // Banyak tab: label pendek juga di desktop dan email staf disembunyikan (CSS `.bo-app:has(.bo-tabs--padat)`; CR-063
  // menghitung menu aplikasi yang dibuka, jadi kelas ditentukan di sini, bukan di kerangka server).
  const kelasNav = ["bo-tabs", muat === null ? null : "bo-tabs--terukur", menu.length > BATAS_TAB_PANJANG ? "bo-tabs--padat" : null].filter((k) => k !== null).join(" ");
  return (
    <nav
      ref={navRef}
      className={kelasNav}
      aria-label="Menu"
      onFocus={() => {
        setFokusDalam(true);
      }}
      onBlur={(e) => {
        if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) setFokusDalam(false);
      }}
    >
      {menu.slice(0, tampil).map((i, k) => {
        const n = jumlah[k] ?? null;
        return (
          <Link
            key={i.href}
            href={i.href}
            prefetch={false}
            className="bo-tabs__item"
            aria-current={aktif(i.href) ? "page" : undefined}
            aria-label={n === null ? i.label : `${i.label}, ${n} menunggu`}
          >
            <span className="bo-tab__panjang">{i.label}</span>
            <span className="bo-tab__pendek" aria-hidden="true">
              {i.labelPendek ?? i.label}
            </span>
            {n === null ? null : (
              <span className="bo-n" aria-hidden="true">
                {n}
              </span>
            )}
          </Link>
        );
      })}
      {adaLainnya ? (
        <div
          ref={lainnyaRef}
          className={muat === null ? "bo-lainnya bo-lainnya--ukur" : "bo-lainnya"}
          {...(muat === null ? { "aria-hidden": true, inert: true } : {})}
          onKeyDown={tutupDenganEscape}
          onBlur={tutupSaatFokusKeluar}
        >
          <button
            ref={tombolRef}
            type="button"
            className={lainnyaAktif ? "bo-lainnya__tombol bo-lainnya__tombol--aktif" : "bo-lainnya__tombol"}
            aria-expanded={buka}
            aria-controls={idPanel}
            aria-label={`Lainnya: ${String(sisa.length)} menu${nLainnya === null ? "" : `, ${nLainnya} menunggu`}${lainnyaAktif ? ", berisi halaman ini" : ""}`}
            onClick={() => {
              setBuka((b) => !b);
            }}
          >
            <span>Lainnya</span>
            {nLainnya === null ? null : (
              <span className="bo-n" aria-hidden="true">
                {nLainnya}
              </span>
            )}
            <Icon name="chevron_right" size={16} className="bo-lainnya__panah" />
          </button>
          <ul id={idPanel} className="bo-lainnya__panel" hidden={!buka}>
            {sisa.map((i) => {
              const n = jumlah[menu.indexOf(i)] ?? null;
              return (
                <li key={i.href}>
                  <Link
                    href={i.href}
                    prefetch={false}
                    aria-current={aktif(i.href) ? "page" : undefined}
                    aria-label={n === null ? i.label : `${i.label}, ${n} menunggu`}
                    onClick={() => {
                      setBuka(false);
                    }}
                  >
                    <span>{i.label}</span>
                    {n === null ? null : (
                      <span className="bo-n" aria-hidden="true">
                        {n}
                      </span>
                    )}
                  </Link>
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}
    </nav>
  );
}
