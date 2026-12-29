"use client";

import { Alert, Button, Card, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { jamWib } from "../../lib/beranda/ringkas.ts";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, type Gagal, type KlienMutasi, type Mutasi, type Ringkasan, type StatusCatatan } from "../../lib/mutasi/klien.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { DataDiperbarui, Halaman } from "../Halaman.tsx";
import { PenandaMutasi } from "./bersama.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarMutasiProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
}

const FILTER_STATUS: readonly { readonly kode: StatusCatatan | ""; readonly label: string }[] = [
  { kode: "", label: "Semua status" },
  { kode: "pending_approval", label: "Menunggu persetujuan" },
  { kode: "effective", label: "Berlaku" },
  { kode: "reversal_pending", label: "Pembalik menunggu persetujuan" },
  { kode: "rejected", label: "Ditolak" },
  { kode: "reversed", label: "Dibalik" },
];

/**
 * Daftar mutasi bank (US-1910 AC1, AC6): transfer masuk ke rekening penerimaan Ruang Sehat yang dicatat Keuangan dari
 * rekening koran, terbaru dulu, dengan ringkasan dari server (bukan dihitung dari halaman). Rekening hanya 4 digit
 * terakhir. Otorisasi (hanya Keuangan) tetap di API Rust.
 */
export function DaftarMutasi({ csrfToken, klien }: DaftarMutasiProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const idStatus = useId();
  const [item, setItem] = useState<readonly Mutasi[] | null>(null);
  const [ringkasan, setRingkasan] = useState<Ringkasan | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [status, setStatus] = useState<StatusCatatan | "">("");
  const [cari, setCari] = useState("");
  const [kataKunci, setKataKunci] = useState("");
  /** Jam peramban saat daftar terakhir dimuat ("Data diperbarui"). */
  const [diperbarui, setDiperbarui] = useState<number | null>(null);

  const muat = useCallback(
    async (cursor?: string): Promise<void> => {
      const h = await api.daftar({
        ...(status === "" ? {} : { status }),
        ...(kataKunci === "" ? {} : { q: kataKunci }),
        ...(cursor === undefined ? {} : { cursor }),
      });
      if (!h.ok) {
        setGalat(h);
        return;
      }
      setGalat(null);
      if (cursor === undefined) setDiperbarui(Date.now());
      setItem((lama) => (cursor === undefined ? h.data.items : [...(lama ?? []), ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api, status, kataKunci],
  );

  useEffect(() => {
    void muat();
  }, [muat]);

  useEffect(() => {
    void api.ringkasan().then((h) => {
      if (h.ok) setRingkasan(h.data);
    });
  }, [api]);

  return (
    <Halaman
      judul="Mutasi bank"
      remah={
        <>
          <span>Keuangan</span>
          {diperbarui === null ? null : (
            <>
              <Icon name="chevron_right" size={16} />
              <DataDiperbarui jam={jamWib(new Date(diperbarui))} />
            </>
          )}
        </>
      }
      bantu="Transfer masuk ke rekening penerimaan Ruang Sehat, dicatat dari rekening koran. Mutasi berlaku setelah disetujui orang kedua, lalu dialokasikan ke invoice. Tanggal valuta dalam WIB."
      samping={
        <Link className="rs-btn rs-btn--primary" href="/mutasi-bank/catat" prefetch={false}>
          <Icon name="add" size={18} />
          Catat mutasi
        </Link>
      }
      {...(ringkasan === null
        ? {}
        : {
            bawah: (
              <div className="bo-ubin-baris">
                <div className="bo-ubin-ikon">
                  <span className="bo-ubin-ikon__ik" aria-hidden="true">
                    <Icon name="schedule" size={20} />
                  </span>
                  <small>Menunggu persetujuan</small>
                  <b>
                    {ringkasan.pending_count}
                    <span>mutasi</span>
                  </b>
                  <Link href="/persetujuan-keuangan" prefetch={false}>
                    Persetujuan
                    <Icon name="chevron_right" size={16} />
                  </Link>
                  <span className="bo-ubin-ikon__ket">Pencatatan atau pembalik; alokasi ada di menu Persetujuan Keuangan</span>
                </div>
                <div className="bo-ubin-ikon">
                  <span className="bo-ubin-ikon__ik" aria-hidden="true">
                    <Icon name="account_balance" size={20} />
                  </span>
                  <small>Sisa belum dialokasikan</small>
                  <b>{formatRupiah(ringkasan.unallocated_idr)}</b>
                  <span className="bo-ubin-ikon__ket">Dari mutasi yang berlaku</span>
                </div>
                <div className="bo-ubin-ikon">
                  <span className="bo-ubin-ikon__ik" aria-hidden="true">
                    <Icon name="stacks" size={20} />
                  </span>
                  <small>Perlu tindak lanjut</small>
                  <b>
                    {ringkasan.follow_up_count}
                    <span>mutasi</span>
                  </b>
                  <span className="bo-ubin-ikon__ket">Sisa setelah alokasi, misalnya kelebihan bayar</span>
                </div>
              </div>
            ),
          })}
    >
      <form
        className="bo-filter-baris"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          setKataKunci(cari.trim());
        }}
      >
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select id={idStatus} className="rs-field__input" value={status} onChange={(e) => { setStatus(e.target.value as StatusCatatan | ""); }}>
            {FILTER_STATUS.map((f) => (
              <option key={f.kode} value={f.kode}>
                {f.label}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-filter">
          <TextField label="Cari referensi bank atau pengirim" value={cari} maxLength={100} onChange={(e) => { setCari(e.target.value); }} />
        </div>
        <div className="bo-aksi">
          <Button variant="secondary" type="submit">
            Cari
          </Button>
        </div>
      </form>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar mutasi gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat mutasi" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Belum ada mutasi</h2>
          <p>Catat transfer masuk dari rekening koran dengan tombol Catat mutasi.</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah">
            <caption className="bo-sr">Mutasi bank</caption>
            <thead>
              <tr>
                <th scope="col" className="rs-kol-lebar">
                  Tanggal valuta
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Pengirim
                </th>
                <th scope="col">Referensi bank</th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Nominal
                </th>
                <th scope="col" className="rs-kol-lebar">
                  Alokasi
                </th>
                <th scope="col">Status</th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((m) => {
                const berlaku = m.status === "effective";
                const bisaAlokasi = berlaku && m.unallocated_idr > 0;
                const persen = m.amount_idr > 0 ? Math.min(100, Math.round((m.allocated_idr / m.amount_idr) * 100)) : 0;
                return (
                  <tr key={m.bank_statement_entry_id}>
                    <td className="bo-angka rs-kol-lebar">{formatTanggal(m.value_date)}</td>
                    <td className="rs-kol-lebar">
                      <strong>{m.payer_name}</strong>
                      <span className="bo-sub">Rek. •••• {m.payer_account_last4}</span>
                    </td>
                    <th scope="row" className="bo-sel-ref rs-sel-utama">
                      {m.bank_reference}
                      <span className="bo-sub">
                        {m.destination_bank_name} •••• {m.destination_account_last4}
                      </span>
                      <RingkasPonsel
                        butir={[
                          { label: "Nominal", nilai: <strong className="bo-angka">{formatRupiah(m.amount_idr)}</strong> },
                          { label: "Valuta", nilai: <span className="bo-angka">{formatTanggal(m.value_date)}</span> },
                          { label: "Pengirim", nilai: `${m.payer_name} (rek. •••• ${m.payer_account_last4})`, penuh: true },
                          {
                            label: "Alokasi",
                            penuh: true,
                            nilai: !berlaku
                              ? m.status === "pending_approval"
                                ? "Setelah disetujui"
                                : "—"
                              : m.unallocated_idr === 0
                                ? "Habis dialokasikan"
                                : `${String(persen)}% · sisa ${formatRupiah(m.unallocated_idr)}`,
                          },
                        ]}
                      />
                    </th>
                    <td className="bo-kanan bo-angka rs-kol-lebar">
                      <strong>{formatRupiah(m.amount_idr)}</strong>
                    </td>
                    <td className="rs-kol-lebar">
                      {berlaku ? (
                        <span className="bo-alokasi">
                          <svg className="bo-alokasi__jalur" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true" focusable="false">
                            <rect className="bo-alokasi__latar" x={0} y={0} width={100} height={6} rx={3} />
                            <rect className="bo-alokasi__isi" x={0} y={0} width={persen} height={6} rx={3} />
                          </svg>
                          <span className="bo-angka">
                            {m.unallocated_idr === 0 ? "Habis dialokasikan" : `${String(persen)}% · sisa ${formatRupiah(m.unallocated_idr)}`}
                          </span>
                        </span>
                      ) : (
                        <span className="bo-sub">{m.status === "pending_approval" ? "Setelah disetujui" : "—"}</span>
                      )}
                    </td>
                    <td className="rs-sel-status">
                      <PenandaMutasi m={m} />
                    </td>
                    <td className="bo-kanan rs-sel-aksi">
                      <Link
                        className={bisaAlokasi ? "rs-btn rs-btn--primary bo-btn-kecil" : "bo-tautan-baris"}
                        href={bisaAlokasi ? `/mutasi-bank/${m.bank_statement_entry_id}/alokasi` : `/mutasi-bank/${m.bank_statement_entry_id}`}
                        prefetch={false}
                        aria-label={`${bisaAlokasi ? "Alokasikan" : "Buka"} mutasi ${m.bank_reference}`}
                      >
                        {bisaAlokasi ? "Alokasikan" : "Lihat"}
                        {bisaAlokasi ? null : <Icon name="chevron_right" size={16} />}
                      </Link>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="bo-kaki-tabel">
            <span>
              {item.length}
              {berikut === null ? "" : "+"} mutasi &middot; nominal dalam rupiah
            </span>
            {berikut === null ? (
              <span>Tanggal valuta dalam WIB</span>
            ) : (
              <Button variant="secondary" onClick={() => void muat(berikut)}>
                Muat lebih banyak
              </Button>
            )}
          </div>
        </div>
      )}
    </Halaman>
  );
}
