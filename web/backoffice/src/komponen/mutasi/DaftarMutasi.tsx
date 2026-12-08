"use client";

import { Alert, Button, Card, StatTile, TextField } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, type Gagal, type KlienMutasi, type Mutasi, type Ringkasan, type StatusCatatan } from "../../lib/mutasi/klien.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { PenandaMutasi } from "./bersama.tsx";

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
    <>
      <div className="bo-judul-baris bo-judul-kepala">
        <h1>Mutasi bank</h1>
        <div className="bo-aksi">
          <Link className="rs-btn rs-btn--primary" href="/mutasi-bank/catat" prefetch={false}>
            Catat mutasi
          </Link>
        </div>
      </div>
      <p className="bo-bantu">
        Transfer masuk ke rekening penerimaan Ruang Sehat, dicatat dari rekening koran. Mutasi berlaku setelah disetujui orang kedua, lalu dialokasikan ke
        invoice. Tanggal valuta dalam WIB.
      </p>
      {ringkasan === null ? null : (
        <div className="bo-ringkas">
          <StatTile label="Menunggu persetujuan" value={`${String(ringkasan.pending_count)} mutasi`} detail="Pencatatan atau pembalik; alokasi ada di menu Persetujuan Keuangan" />
          <StatTile label="Sisa belum dialokasikan" value={formatRupiah(ringkasan.unallocated_idr)} detail="Dari mutasi yang berlaku" />
          <StatTile label="Perlu tindak lanjut" value={`${String(ringkasan.follow_up_count)} mutasi`} detail="Sisa setelah alokasi, misalnya kelebihan bayar" />
        </div>
      )}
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
          {galat.pesan}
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
          <table className="bo-tabel">
            <caption className="bo-sr">Mutasi bank</caption>
            <thead>
              <tr>
                <th scope="col">Tanggal valuta</th>
                <th scope="col">Referensi bank</th>
                <th scope="col">Pengirim</th>
                <th scope="col" className="bo-kanan">
                  Nominal
                </th>
                <th scope="col" className="bo-kanan">
                  Teralokasi
                </th>
                <th scope="col" className="bo-kanan">
                  Sisa
                </th>
                <th scope="col">Status</th>
                <th scope="col">Aksi</th>
              </tr>
            </thead>
            <tbody>
              {item.map((m) => {
                const berlaku = m.status === "effective";
                const bisaAlokasi = berlaku && m.unallocated_idr > 0;
                return (
                  <tr key={m.bank_statement_entry_id}>
                    <td className="bo-angka">{formatTanggal(m.value_date)}</td>
                    <th scope="row">
                      {m.bank_reference}
                      <span className="bo-sub">
                        {m.destination_bank_name} •••• {m.destination_account_last4}
                      </span>
                    </th>
                    <td>
                      {m.payer_name}
                      <span className="bo-sub">Rek. •••• {m.payer_account_last4}</span>
                    </td>
                    <td className="bo-kanan bo-angka">{formatRupiah(m.amount_idr)}</td>
                    <td className="bo-kanan bo-angka">{berlaku ? formatRupiah(m.allocated_idr) : "—"}</td>
                    <td className="bo-kanan bo-angka">
                      <strong>{berlaku ? formatRupiah(m.unallocated_idr) : "—"}</strong>
                    </td>
                    <td>
                      <PenandaMutasi m={m} />
                    </td>
                    <td>
                      <Link
                        className={bisaAlokasi ? "rs-btn rs-btn--primary" : "rs-btn rs-btn--secondary"}
                        href={bisaAlokasi ? `/mutasi-bank/${m.bank_statement_entry_id}/alokasi` : `/mutasi-bank/${m.bank_statement_entry_id}`}
                        prefetch={false}
                        aria-label={`${bisaAlokasi ? "Alokasikan" : "Buka"} mutasi ${m.bank_reference}`}
                      >
                        {bisaAlokasi ? "Alokasikan" : "Buka"}
                      </Link>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <div>
              <Button variant="secondary" onClick={() => void muat(berikut)}>
                Muat lebih banyak
              </Button>
            </div>
          )}
        </div>
      )}
    </>
  );
}
