"use client";

import { Icon, type IconName } from "@rs/ui";
import Link from "next/link";
import { useEffect, useState, type ReactNode } from "react";
import {
  formatLama,
  jamWib,
  keputusanUntukAplikasi,
  labelJumlah,
  menitSejak,
  nilaiJumlah,
  salam,
  tanggalPanjangWib,
  type InvoiceLewatJatuhTempo,
  type KeputusanTujuhHari,
} from "../../lib/beranda/ringkas.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { infoAplikasi, type KodeAplikasi } from "../../lib/navigasi.ts";
import { DataDiperbarui, Halaman } from "../Halaman.tsx";
import { useAntrean, type DataAntrean } from "../PenyediaAntrean.tsx";

/** Data dimuat ulang saat Beranda dibuka lagi bila lebih tua dari ini (pemuatan awal dilakukan kerangka). */
const SEGAR_MS = 30_000;

interface BarisKartu {
  readonly kunci: string;
  readonly nama: string;
  readonly nilai: string;
}

interface KartuAntreanProps {
  readonly judul: string;
  readonly ikon: IconName;
  readonly nada?: "amber" | "teal";
  readonly angka: string | null;
  readonly satuan: string;
  readonly keterangan?: ReactNode;
  readonly baris: readonly BarisKartu[];
  readonly href: string;
  readonly utama?: boolean;
}

/** Kartu satu antrean: angka, pengajuan terlama, tiga butir terlama, tombol "Buka antrean". `angka` null = gagal dimuat. */
function KartuAntrean({ judul, ikon, nada, angka, satuan, keterangan, baris, href, utama }: KartuAntreanProps) {
  return (
    <section className="bo-kartu bo-q" aria-label={judul}>
      <div className="bo-q__kepala">
        <span className={nada === undefined ? "bo-q__ik" : `bo-q__ik bo-q__ik--${nada}`} aria-hidden="true">
          <Icon name={ikon} size={20} />
        </span>
        <h2>{judul}</h2>
      </div>
      {angka === null ? (
        <p className="bo-q__galat">Angka belum dapat dimuat. Buka antrean untuk melihat datanya.</p>
      ) : (
        <>
          <p className="bo-q__besar">
            {angka}
            <span>{satuan}</span>
          </p>
          {keterangan === undefined ? null : <p className="bo-q__lama">{keterangan}</p>}
          {baris.length === 0 ? null : (
            <ul>
              {baris.map((b) => (
                <li key={b.kunci}>
                  <span>{b.nama}</span>
                  <span>{b.nilai}</span>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <div className="bo-q__aksi">
        <Link className={utama === true ? "rs-btn rs-btn--primary" : "rs-btn rs-btn--secondary"} href={href} prefetch={false} aria-label={`Buka antrean ${judul}`}>
          Buka antrean
          {utama === true ? <Icon name="arrow_forward" size={16} /> : null}
        </Link>
      </div>
    </section>
  );
}

/**
 * Batang sebaran "N pekerjaan menunggu di K antrean Anda" (dekoratif: setiap angka tertulis di legenda). Angka besar
 * adalah jumlah beberapa antrean yang berbeda jenis, dan sebagian (mis. catatan Persetujuan Keuangan milik sendiri)
 * diputuskan staf lain, jadi judulnya menyebut banyak antrean, bukan "menunggu Anda" (TD-596).
 */
function Sebaran({ bagian, total, adaLebih }: { bagian: readonly { label: string; nilai: number; tampil: string; kelas: string }[]; total: number; adaLebih: boolean }) {
  const isi = bagian.filter((b) => b.nilai > 0);
  const celah = 0.8;
  const lebarTersedia = 100 - celah * Math.max(0, isi.length - 1);
  let x = 0;
  return (
    <div className="bo-sebaran">
      <p className="bo-sebaran__atas">
        <b>
          {total}
          {adaLebih ? "+" : ""}
        </b>
        <span>{bagian.length > 1 ? `pekerjaan menunggu di ${String(bagian.length)} antrean Anda` : "pekerjaan menunggu di antrean Anda"}</span>
      </p>
      <svg className="bo-sebaran__batang" viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true" focusable="false">
        {isi.map((b) => {
          const w = total === 0 ? 0 : (b.nilai / total) * lebarTersedia;
          const el = <rect key={b.label} className={b.kelas} x={x} y={0} width={w} height={10} rx={1.2} />;
          x += w + celah;
          return el;
        })}
      </svg>
      <ul className="bo-sebaran__legenda">
        {bagian.map((b) => (
          <li key={b.label}>
            <i className={b.kelas} aria-hidden="true" />
            {b.label}
            <b>{b.tampil}</b>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Kartu "Keputusan Anda, 7 hari" (`me/decision-summary`): garis per hari WIB; `data` null = gagal dimuat (kartu lain tetap tampil). */
export function KartuKeputusan({ data }: { data: KeputusanTujuhHari | null }) {
  if (data === null) {
    return (
      <section className="bo-kartu" aria-label="Keputusan Anda, 7 hari">
        <div className="bo-kartu__kepala">
          <h2>Keputusan Anda, 7 hari</h2>
        </div>
        <p className="bo-kosong-beranda">Ringkasan keputusan belum dapat dimuat.</p>
      </section>
    );
  }
  const maks = Math.max(1, ...data.perHari.map((h) => h.jumlah));
  const n = data.perHari.length;
  const koordinat = data.perHari.map((h, i) => ({ x: n <= 1 ? 150 : (i / (n - 1)) * 300, y: 66 - (h.jumlah / maks) * 56 }));
  const garis = koordinat.map((k) => `${String(k.x)},${String(k.y)}`).join(" ");
  const akhir = koordinat[koordinat.length - 1];
  return (
    <section className="bo-kartu" aria-label="Keputusan Anda, 7 hari">
      <div className="bo-kartu__kepala">
        <h2>Keputusan Anda, 7 hari</h2>
        <span className="bo-grow" />
        <b className="bo-q__besar">{data.total}</b>
      </div>
      {data.total === 0 ? <p className="bo-kosong-beranda">Belum ada keputusan dalam 7 hari terakhir.</p> : null}
      <div className="bo-tren">
        <div className="bo-tren__plot">
          <svg viewBox="0 0 300 72" preserveAspectRatio="none" aria-hidden="true" focusable="false">
            {n > 1 ? <polygon className="bo-tren__area" points={`0,72 ${garis} 300,72`} /> : null}
            <polyline points={garis} />
          </svg>
          {akhir === undefined ? null : (
            <span className="bo-tren__titik" aria-hidden="true" style={{ left: `${String((akhir.x / 300) * 100)}%`, top: `${String((akhir.y / 72) * 100)}%` }} />
          )}
        </div>
        <ul className="bo-tren__label">
          {data.perHari.map((h) => (
            <li key={h.tanggal}>
              {h.label}
              <span className="bo-sr">
                {" "}
                {h.tanggal}: {h.jumlah} keputusan
              </span>
            </li>
          ))}
        </ul>
      </div>
      {data.rincian.length === 0 ? null : (
        <ul className="bo-tren__rincian" aria-label="Rincian menurut jenis">
          {data.rincian.map((r) => (
            <li key={r.label}>
              {r.label}
              <b>{r.jumlah}</b>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/**
 * Kartu "Invoice lewat jatuh tempo" (`overdue-invoice-summary`): jumlah, total, dan paling banyak 5 invoice terlama.
 * Tautan "Lihat semua" hanya bila `href` ada (Keuangan); Super Admin melihat ringkasan tanpa tautan karena daftar invoice
 * hanya untuk Keuangan (KEPUTUSAN-1584). `data` null = gagal dimuat.
 */
export function KartuInvoiceLewat({ data, href }: { data: InvoiceLewatJatuhTempo | null; href?: string }) {
  return (
    <section className="bo-kartu" aria-label="Invoice lewat jatuh tempo">
      <div className="bo-kartu__kepala">
        <h2>Invoice lewat jatuh tempo</h2>
        <span className="bo-grow" />
        {href === undefined ? null : (
          <Link href={href} prefetch={false}>
            Lihat semua
            <Icon name="chevron_right" size={16} />
          </Link>
        )}
      </div>
      {data === null ? (
        <p className="bo-kosong-beranda">Ringkasan invoice belum dapat dimuat.</p>
      ) : data.jumlah === 0 ? (
        <p className="bo-kosong-beranda">Tidak ada invoice yang lewat jatuh tempo.</p>
      ) : (
        <>
          <p className="bo-inv__ringkas">
            <b className="bo-nilai-warning">{data.jumlah}</b>
            <span>invoice · total {formatRupiah(data.total)}</span>
          </p>
          <ul className="bo-inv__daftar">
            {data.items.map((i) => (
              <li key={i.id}>
                <span>
                  <b>{i.nomor}</b>
                  <small>{i.perusahaan}</small>
                </span>
                <span>
                  <b>{formatRupiah(i.total)}</b>
                  <small>{i.hariLewat} hari lewat</small>
                </span>
              </li>
            ))}
          </ul>
          {data.jumlah > data.items.length ? <p className="bo-inv__lanjut">Menampilkan {data.items.length} yang paling lama lewat.</p> : null}
        </>
      )}
    </section>
  );
}

/** Kartu Keuangan: ringkasan mutasi dari `bank-statement-summary`. */
export function KartuKeuangan({ mutasi }: { mutasi: NonNullable<DataAntrean["mutasi"]> | null }) {
  return (
    <section className="bo-kartu" aria-label="Keuangan">
      <div className="bo-kartu__kepala">
        <h2>Keuangan</h2>
        <span className="bo-grow" />
        <Link href="/mutasi-bank" prefetch={false}>
          Mutasi bank
          <Icon name="chevron_right" size={16} />
        </Link>
      </div>
      {mutasi === null ? (
        <p className="bo-kosong-beranda">Ringkasan mutasi belum dapat dimuat.</p>
      ) : (
        <dl className="bo-fin">
          <div>
            <dt>Mutasi menunggu keputusan</dt>
            <dd className={mutasi.pending_count > 0 ? "bo-nilai-warning" : undefined}>{mutasi.pending_count}</dd>
          </div>
          <div>
            <dt>Perlu tindak lanjut</dt>
            <dd>{mutasi.follow_up_count}</dd>
          </div>
          <div>
            <dt>Sisa belum dialokasikan</dt>
            <dd>{formatRupiah(mutasi.unallocated_idr)}</dd>
          </div>
        </dl>
      )}
    </section>
  );
}

/**
 * Lama tunggu terpanjang: dari `tertua` (`work-queue-summary`, mencakup seluruh antrean) bila ada; selain itu dari
 * halaman yang dimuat (batas bawah, tanpa mengandalkan urutan API).
 */
function terlama(items: readonly { readonly waktu: string }[], kini: number, tertua?: string | null): string | null {
  if (tertua !== undefined) return tertua === null ? null : formatLama(menitSejak(tertua, kini));
  if (items.length === 0) return null;
  return formatLama(Math.max(...items.map((i) => menitSejak(i.waktu, kini))));
}

/**
 * Beranda staf (CR-055, opsi B KEPUTUSAN-1577/1584): kepala dengan salam, email, sub-peran, dan batang sebaran "N
 * pekerjaan menunggu di K antrean Anda"; kartu per antrean yang berlaku untuk sub-peran (jumlah persis dan tertua menunggu dari
 * `work-queue-summary`; "N+" hanya bila ringkasan gagal); kartu Keuangan, "Invoice lewat jatuh tempo", dan "Keputusan
 * Anda, 7 hari". Semua angka lewat kerangka (PenyediaAntrean); galat satu kartu tidak menjatuhkan Beranda.
 */
/** Aplikasi Back Office tiap kartu Beranda (CR-063): sama dengan aplikasi halaman tujuan kartu di navigasi. */
const APLIKASI_KARTU = {
  identitas: "patient_app",
  perusahaan: "corporate_web",
  pemulihan: "corporate_web",
  invoiceLewat: "corporate_web",
  persetujuan: "general",
  mutasi: "general",
  integrasi: "partner_portal",
} as const satisfies Record<string, KodeAplikasi>;

/** Aplikasi yang punya jenis keputusan "Keputusan Anda" (verifikasi identitas, perusahaan/pemulihan, Persetujuan Keuangan). */
const APLIKASI_KEPUTUSAN: readonly KodeAplikasi[] = ["patient_app", "corporate_web", "general"];

/** Data Beranda tanpa kartu milik aplikasi lain (kunci kartu dibuang = "tidak berlaku", sama dengan sub-peran lain). */
export function saringData(semua: DataAntrean, aplikasi: KodeAplikasi | undefined): DataAntrean {
  if (aplikasi === undefined) return semua;
  const buang = new Set<string>(Object.entries(APLIKASI_KARTU).filter(([, a]) => a !== aplikasi).map(([k]) => k));
  if (!APLIKASI_KEPUTUSAN.includes(aplikasi)) buang.add("keputusan");
  const sisa = Object.fromEntries(Object.entries(semua).filter(([k]) => !buang.has(k))) as unknown as DataAntrean;
  // "Keputusan Anda" dihitung ulang dari jenis keputusan milik aplikasi ini saja.
  return sisa.keputusan === undefined || sisa.keputusan === null ? sisa : { ...sisa, keputusan: keputusanUntukAplikasi(sisa.keputusan, aplikasi) };
}

/**
 * Beranda staf. `aplikasi` (CR-063, beranda `/aplikasi/<slug>`): hanya kartu milik aplikasi itu. Kartu "Keputusan
 * Anda" tampil di aplikasi yang punya jenis keputusan dan hanya menghitung jenis keputusan milik aplikasi itu.
 */
export function Beranda({ sekarang, aplikasi }: { sekarang?: () => number; aplikasi?: KodeAplikasi }) {
  const { data: semua, email, subPeran, memuat, muatUlang } = useAntrean();
  const data = saringData(semua, aplikasi);
  const [kini, setKini] = useState<number | null>(null);

  useEffect(() => {
    // Hanya saat Beranda dipasang: pemuatan awal dilakukan kerangka.
    if (data.dimuatPada !== null && Date.now() - data.dimuatPada > SEGAR_MS) muatUlang();
  }, []);

  useEffect(() => {
    setKini((sekarang ?? Date.now)());
  }, [sekarang, data.dimuatPada]);

  const jamPeramban = kini ?? data.dimuatPada ?? 0;
  // bo33/bo34: lama tunggu semua kartu ("Terlama" dan baris) dihitung terhadap `as_of` server (waktu angka dihitung),
  // bukan jam peramban, supaya sejalan dengan jumlah persis dan jam "Data diperbarui"; jam peramban hanya bila tanpa
  // `as_of` (ringkasan tidak dimuat, gagal, atau `as_of` tidak sah).
  const t = data.asOfServer ?? jamPeramban;
  const kartu: ReactNode[] = [];
  const bagian: { label: string; nilai: number; tampil: string; kelas: string }[] = [];
  let adaLebih = false;

  if (data.identitas !== undefined) {
    const r = data.identitas;
    const items = r?.items ?? [];
    const ktp = items.filter((i) => i.document_type === "ktp").length;
    const kk = items.filter((i) => i.document_type === "kk").length;
    const lama = terlama(items.map((i) => ({ waktu: i.submitted_at })), t, r?.tertua);
    if (r !== null) {
      bagian.push({ label: "Verifikasi identitas", nilai: nilaiJumlah(r), tampil: labelJumlah(r), kelas: "bo-w1" });
      adaLebih ||= r.hasMore && r.total === undefined;
    }
    kartu.push(
      <KartuAntrean
        key="identitas"
        judul="Verifikasi identitas"
        ikon="id_card"
        angka={r === null ? null : labelJumlah(r)}
        satuan="menunggu"
        keterangan={
          lama === null ? undefined : (
            <>
              Terlama <b>{lama}</b>
              {r !== null && (r.hasMore || (r.total ?? 0) > items.length) ? null : ` · KTP ${String(ktp)} · KK ${String(kk)}`}
            </>
          )
        }
        baris={items.slice(0, 3).map((i) => ({ kunci: i.identity_verification_request_id, nama: i.full_name, nilai: formatLama(menitSejak(i.submitted_at, t)) }))}
        href="/verifikasi"
        utama={kartu.length === 0}
      />,
    );
  }
  if (data.perusahaan !== undefined) {
    const r = data.perusahaan;
    const items = r?.items ?? [];
    const lama = terlama(items.map((i) => ({ waktu: i.submitted_at })), t, r?.tertua);
    if (r !== null) {
      bagian.push({ label: "Verifikasi perusahaan", nilai: nilaiJumlah(r), tampil: labelJumlah(r), kelas: "bo-w2" });
      adaLebih ||= r.hasMore && r.total === undefined;
    }
    kartu.push(
      <KartuAntrean
        key="perusahaan"
        judul="Verifikasi perusahaan"
        ikon="domain"
        angka={r === null ? null : labelJumlah(r)}
        satuan="siap diverifikasi"
        keterangan={lama === null ? undefined : <>Terlama <b>{lama}</b></>}
        baris={items.slice(0, 3).map((i) => ({ kunci: i.corporate_client_id, nama: i.legal_name, nilai: formatLama(menitSejak(i.submitted_at, t)) }))}
        href="/verifikasi-perusahaan"
        utama={kartu.length === 0}
      />,
    );
  }
  if (data.pemulihan !== undefined) {
    const r = data.pemulihan;
    const items = r?.items ?? [];
    const lama = terlama(items.map((i) => ({ waktu: i.created_at })), t, r?.tertua);
    if (r !== null) {
      bagian.push({ label: "Pemulihan akses HR", nilai: nilaiJumlah(r), tampil: labelJumlah(r), kelas: "bo-w3" });
      adaLebih ||= r.hasMore && r.total === undefined;
    }
    kartu.push(
      <KartuAntrean
        key="pemulihan"
        judul="Pemulihan akses HR"
        ikon="key"
        nada="amber"
        angka={r === null ? null : labelJumlah(r)}
        satuan="permintaan"
        keterangan={
          <>
            {lama === null ? null : (
              <>
                Terlama <b>{lama}</b> ·{" "}
              </>
            )}
            tab {data.pemulihanTab ?? ""}
            {data.pemulihanDiambil === undefined || data.pemulihanDiambil === 0 ? null : (
              <>
                {" "}
                · <b>{data.pemulihanDiambil}</b> lagi di tab Menunggu verifikasi
              </>
            )}
          </>
        }
        baris={items.slice(0, 3).map((i) => ({ kunci: i.request_id, nama: i.corporate_legal_name, nilai: formatLama(menitSejak(i.created_at, t)) }))}
        href="/pemulihan-akses"
        utama={kartu.length === 0}
      />,
    );
  }
  if (data.persetujuan !== undefined) {
    const r = data.persetujuan;
    const ringkas = data.persetujuanRingkas;
    const jumlah = ringkas?.total ?? r?.length ?? null;
    const milikSaya = r?.filter((i) => i.requested_by_me).length ?? 0;
    const lama = ringkas === undefined ? null : terlama([], t, ringkas.tertua);
    if (jumlah !== null) bagian.push({ label: "Persetujuan Keuangan", nilai: jumlah, tampil: String(jumlah), kelas: "bo-w4" });
    kartu.push(
      <KartuAntrean
        key="persetujuan"
        judul="Persetujuan Keuangan"
        ikon="shield"
        nada="teal"
        angka={jumlah === null ? null : String(jumlah)}
        satuan="menunggu"
        keterangan={
          jumlah === null || jumlah === 0 ? undefined : (
            <>
              {lama === null ? null : (
                <>
                  Terlama <b>{lama}</b>
                  {r === null ? null : " · "}
                </>
              )}
              {r === null ? null : (
                <>
                  <b>{milikSaya}</b> diajukan oleh Anda (diputuskan staf lain)
                </>
              )}
            </>
          )
        }
        baris={(r ?? []).slice(0, 3).map((i) => ({
          kunci: i.id,
          nama: i.bank_reference,
          nilai: i.status === "reversal_pending" ? "Pembalik" : formatRupiah(i.amount_idr),
        }))}
        href="/persetujuan-keuangan"
        utama={kartu.length === 0}
      />,
    );
  }

  if (data.integrasi !== undefined) {
    // US-1405 AC2: peringatan rekanan berintegrasi Terganggu (bukan antrean keputusan; tidak masuk batang sebaran).
    const r = data.integrasi;
    const lama = r === null ? null : terlama([], t, r.tertua);
    kartu.push(
      <KartuAntrean
        key="integrasi"
        judul="Integrasi terganggu"
        ikon="warning"
        nada="amber"
        angka={r === null ? null : String(r.total)}
        satuan="rekanan"
        keterangan={
          r === null ? undefined : r.total === 0 ? (
            "Semua integrasi Aktif berjalan"
          ) : (
            <>
              Terlama <b>{lama ?? "-"}</b> · tidak tampil untuk pasien
            </>
          )
        }
        baris={[]}
        href="/integrasi-rekanan"
        utama={kartu.length === 0}
      />,
    );
  }

  const total = bagian.reduce((s, b) => s + b.nilai, 0);
  const baris2: ReactNode[] = [];
  if (data.mutasi !== undefined) baris2.push(<KartuKeuangan key="keuangan" mutasi={data.mutasi} />);
  if (data.invoiceLewat !== undefined) {
    // Daftar invoice hanya untuk Keuangan (KEPUTUSAN-1584): Super Admin melihat ringkasan tanpa tautan.
    baris2.push(<KartuInvoiceLewat key="invoice" data={data.invoiceLewat} {...(subPeran.includes("Keuangan") ? { href: "/invoice-korporat?status=overdue" } : {})} />);
  }
  if (data.keputusan !== undefined) baris2.push(<KartuKeputusan key="keputusan" data={data.keputusan} />);
  const kelasBaris2 = baris2.length >= 3 ? "bo-baris-2 bo-baris-2--tiga" : baris2.length === 2 ? "bo-baris-2" : "bo-baris-2 bo-baris-2--tunggal";

  return (
    <Halaman
      judul={<span suppressHydrationWarning>{kini === null ? "Beranda" : salam(new Date(kini))}</span>}
      remah={
        data.dimuatPada === null ? (
          memuat ? (
            <span className="bo-langsung">Memuat data…</span>
          ) : aplikasi === undefined ? undefined : (
            <span className="bo-remah-aplikasi">{infoAplikasi(aplikasi).nama}</span>
          )
        ) : (
          <>
            {aplikasi === undefined ? null : (
              <>
                <span className="bo-remah-aplikasi">{infoAplikasi(aplikasi).nama}</span>
                <span className="bo-remah-aplikasi__pemisah" aria-hidden="true">
                  ·
                </span>
              </>
            )}
            <DataDiperbarui jam={jamWib(new Date(data.waktuData ?? data.dimuatPada))} />
            <span aria-hidden="true">·</span>
            <span>{tanggalPanjangWib(new Date(data.waktuData ?? data.dimuatPada))}</span>
          </>
        )
      }
      sub={
        email === null && subPeran.length === 0 ? undefined : (
          <div>
            {email === null ? null : <span>{email}</span>}
            {subPeran.length === 0 ? null : (
              <ul className="bo-peran" aria-label="Sub-peran Anda">
                {subPeran.map((s) => (
                  <li key={s}>{s}</li>
                ))}
              </ul>
            )}
          </div>
        )
      }
      samping={bagian.length === 0 ? undefined : <Sebaran bagian={bagian} total={total} adaLebih={adaLebih} />}
      lembar="polos"
    >
      {kartu.length === 0 ? (
        <section className="bo-kartu">
          <p className="bo-kosong-beranda">Pilih menu di atas untuk memulai.</p>
        </section>
      ) : (
        <div className="bo-antrean-grid">{kartu}</div>
      )}
      {baris2.length === 0 ? null : <div className={kelasBaris2}>{baris2}</div>}
    </Halaman>
  );
}
