"use client";

import { Icon, type IconName } from "@rs/ui";
import Link from "next/link";
import { useEffect, useState, type ReactNode } from "react";
import {
  formatLama,
  jamWib,
  labelJumlah,
  menitSejak,
  nilaiJumlah,
  salam,
  tanggalPanjangWib,
  type InvoiceLewatJatuhTempo,
  type KeputusanTujuhHari,
} from "../../lib/beranda/ringkas.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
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

/** Batang sebaran "N pekerjaan menunggu Anda" (dekoratif: setiap angka tertulis di legenda). */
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
        <span>pekerjaan menunggu Anda</span>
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

/** Kartu "Keputusan Anda, 7 hari" (menunggu API, opsi B): hanya dirender bila datanya ada. */
export function KartuKeputusan({ data }: { data: KeputusanTujuhHari }) {
  const maks = Math.max(1, ...data.perHari.map((h) => h.jumlah));
  const n = data.perHari.length;
  const titik = data.perHari.map((h, i) => `${String(n <= 1 ? 0 : (i / (n - 1)) * 300)},${String(68 - (h.jumlah / maks) * 60)}`);
  return (
    <section className="bo-kartu" aria-label="Keputusan Anda, 7 hari">
      <div className="bo-kartu__kepala">
        <h2>Keputusan Anda, 7 hari</h2>
        <span className="bo-grow" />
        <b className="bo-q__besar">{data.total}</b>
      </div>
      <div className="bo-tren">
        <svg viewBox="0 0 300 72" preserveAspectRatio="none" aria-hidden="true" focusable="false">
          <polyline points={titik.join(" ")} />
        </svg>
        <ul className="bo-tren__label">
          {data.perHari.map((h) => (
            <li key={h.label}>
              {h.label}
              <span className="bo-sr">: {h.jumlah} keputusan</span>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}

/** Kartu Keuangan: ringkasan mutasi dari `bank-statement-summary`; sel invoice lewat jatuh tempo hanya bila ada data (opsi B). */
export function KartuKeuangan({ mutasi, invoiceLewat }: { mutasi: NonNullable<DataAntrean["mutasi"]> | null; invoiceLewat?: InvoiceLewatJatuhTempo }) {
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
          {invoiceLewat === undefined ? null : (
            <div>
              <dt>Invoice lewat jatuh tempo</dt>
              <dd>{invoiceLewat.jumlah}</dd>
            </div>
          )}
        </dl>
      )}
    </section>
  );
}

/** Lama tunggu terpanjang di halaman yang dimuat (tanpa mengandalkan urutan API). */
function terlama(items: readonly { readonly waktu: string }[], kini: number): string | null {
  if (items.length === 0) return null;
  return formatLama(Math.max(...items.map((i) => menitSejak(i.waktu, kini))));
}

/**
 * Beranda staf (CR-055, opsi A untuk paket 1; owner kemudian memilih opsi B, backend menyusul): kepala dengan salam,
 * email, sub-peran, dan batang sebaran "N pekerjaan menunggu Anda"; kartu per antrean yang berlaku untuk sub-peran;
 * kartu Keuangan. Semua angka dari endpoint yang sudah ada lewat kerangka (PenyediaAntrean). Total di atas 20 tampil
 * "20+" sampai API total tersedia. Kartu "Invoice lewat jatuh tempo" dan "Keputusan Anda 7 hari" hanya muncul bila
 * datanya ada (belum ada endpoint; tidak dipanggil).
 */
export function Beranda({ sekarang }: { sekarang?: () => number }) {
  const { data, email, subPeran, memuat, muatUlang } = useAntrean();
  const [kini, setKini] = useState<number | null>(null);

  useEffect(() => {
    // Hanya saat Beranda dipasang: pemuatan awal dilakukan kerangka.
    if (data.dimuatPada !== null && Date.now() - data.dimuatPada > SEGAR_MS) muatUlang();
  }, []);

  useEffect(() => {
    setKini((sekarang ?? Date.now)());
  }, [sekarang, data.dimuatPada]);

  const t = kini ?? data.dimuatPada ?? 0;
  const kartu: ReactNode[] = [];
  const bagian: { label: string; nilai: number; tampil: string; kelas: string }[] = [];
  let adaLebih = false;

  if (data.identitas !== undefined) {
    const r = data.identitas;
    const items = r?.items ?? [];
    const ktp = items.filter((i) => i.document_type === "ktp").length;
    const kk = items.filter((i) => i.document_type === "kk").length;
    const lama = terlama(items.map((i) => ({ waktu: i.submitted_at })), t);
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
              {r?.hasMore === true ? null : ` · KTP ${String(ktp)} · KK ${String(kk)}`}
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
    const lama = terlama(items.map((i) => ({ waktu: i.submitted_at })), t);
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
        satuan="menunggu"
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
    const lama = terlama(items.map((i) => ({ waktu: i.created_at })), t);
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
    const milikSaya = r?.filter((i) => i.requested_by_me).length ?? 0;
    if (r !== null) bagian.push({ label: "Persetujuan Keuangan", nilai: r.length, tampil: String(r.length), kelas: "bo-w4" });
    kartu.push(
      <KartuAntrean
        key="persetujuan"
        judul="Persetujuan Keuangan"
        ikon="shield"
        nada="teal"
        angka={r === null ? null : String(r.length)}
        satuan="menunggu"
        keterangan={
          r === null || r.length === 0 ? undefined : (
            <>
              <b>{milikSaya}</b> diajukan oleh Anda (diputuskan staf lain)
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

  const total = bagian.reduce((s, b) => s + b.nilai, 0);
  const adaKeuangan = data.mutasi !== undefined || data.invoiceLewat !== undefined;
  const adaBaris2 = adaKeuangan || data.keputusan !== undefined;

  return (
    <Halaman
      judul={<span suppressHydrationWarning>{kini === null ? "Beranda" : salam(new Date(kini))}</span>}
      remah={
        data.dimuatPada === null ? (
          memuat ? (
            <span className="bo-langsung">Memuat data…</span>
          ) : undefined
        ) : (
          <>
            <DataDiperbarui jam={jamWib(new Date(data.dimuatPada))} />
            <span aria-hidden="true">·</span>
            <span>{tanggalPanjangWib(new Date(data.dimuatPada))}</span>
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
      {adaBaris2 ? (
        <div className={adaKeuangan && data.keputusan !== undefined ? "bo-baris-2" : "bo-baris-2 bo-baris-2--tunggal"}>
          {adaKeuangan ? <KartuKeuangan mutasi={data.mutasi ?? null} {...(data.invoiceLewat === undefined ? {} : { invoiceLewat: data.invoiceLewat })} /> : null}
          {data.keputusan === undefined ? null : <KartuKeputusan data={data.keputusan} />}
        </div>
      ) : null}
    </Halaman>
  );
}
