"use client";

import { Alert, Badge, Card, Icon, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatWib } from "../../lib/keluhan/model.ts";
import { buatKlienPenyelesaian, type Catatan, type Gagal, type Kasus, type KlienPenyelesaian } from "../../lib/penyelesaian/klien.ts";
import { labelJenisKasus, labelPenilaian, labelPersetujuan, labelPihak } from "../../lib/penyelesaian/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarPenyelesaianProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPenyelesaian;
}

/** Tautan catat dari antrean: kasus, invoice, nominal, dan sebab diisikan lebih dulu. */
export function tautanCatat(k: Kasus): string {
  const q = new URLSearchParams({ kasus: k.id, invoice: k.invoice_number, nominal: String(k.amount_idr), sebab: k.assessment });
  return `/penyelesaian-kasus/catat?${q.toString()}`;
}

/**
 * Penyelesaian kasus khusus (US-1925 AC1–AC4): antrean dana yang tidak melunasi invoice otomatis (dana ganda, nominal
 * berbeda, dana sesudah batal) dan catatan penyelesaian di luar aplikasi. Catatan berlaku setelah disetujui Keuangan
 * lain; salah dikoreksi dengan catatan pembalik. Otorisasi (hanya Keuangan) tetap di API Rust.
 */
export function DaftarPenyelesaian({ csrfToken, klien }: DaftarPenyelesaianProps) {
  const api = useMemo(() => klien ?? buatKlienPenyelesaian(csrfToken), [klien, csrfToken]);
  const [kasus, setKasus] = useState<readonly Kasus[] | null>(null);
  const [catatan, setCatatan] = useState<readonly Catatan[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);

  useEffect(() => {
    void Promise.all([api.kasus(), api.daftarCatatan()]).then(([k, c]) => {
      if (!k.ok) setGalat(k);
      else setKasus(k.data);
      if (!c.ok) setGalat(c);
      else setCatatan(c.data);
    });
  }, [api]);

  const terbuka = kasus?.filter((k) => !k.noted) ?? [];
  const menunggu = catatan?.filter((c) => c.status === "pending_approval").length ?? 0;
  return (
    <Halaman
      judul="Penyelesaian kasus khusus"
      remah={<span>Keuangan</span>}
      bantu="Dana yang tidak melunasi invoice otomatis, diselesaikan di luar aplikasi (refund, transfer balik, atau kesepakatan). Catatan berlaku setelah disetujui Keuangan lain. Waktu dalam WIB."
      samping={
        <Link className="rs-btn rs-btn--primary" href="/penyelesaian-kasus/catat" prefetch={false}>
          <Icon name="add" size={18} />
          Catat penyelesaian
        </Link>
      }
    >
      {galat === null ? null : (
        <Alert variant="danger" title="Data gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <section aria-labelledby="judul-kasus" className="bo-bagian">
        <h2 id="judul-kasus">Kasus belum dicatat</h2>
        {kasus === null && galat === null ? (
          <Card loading aria-label="Memuat kasus" />
        ) : terbuka.length === 0 ? (
          <p className="bo-bantu">Tidak ada dana yang menunggu catatan penyelesaian.</p>
        ) : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas">
              <caption className="bo-sr">Kasus belum dicatat</caption>
              <thead>
                <tr>
                  <th scope="col" className="rs-kol-lebar">
                    Diterima
                  </th>
                  <th scope="col">Invoice</th>
                  <th scope="col" className="rs-kol-lebar">
                    Sebab
                  </th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Nominal
                  </th>
                  <th scope="col">
                    <span className="bo-sr">Aksi</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {terbuka.map((k) => (
                  <tr key={k.id}>
                    <td className="bo-angka rs-kol-lebar">{formatWib(k.received_at)}</td>
                    <th scope="row" className="bo-sel-ref rs-sel-utama">
                      {k.invoice_number}
                      <span className="bo-sub">{k.company_legal_name}</span>
                      <RingkasPonsel
                        butir={[
                          { label: "Nominal", nilai: <strong className="bo-angka">{formatRupiah(k.amount_idr)}</strong> },
                          { label: "Diterima", nilai: formatWib(k.received_at) },
                          { label: "Sebab", nilai: labelPenilaian(k.assessment), penuh: true },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">{labelPenilaian(k.assessment)}</td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">
                      <strong>{formatRupiah(k.amount_idr)}</strong>
                    </td>
                    <td className="bo-kanan">
                      <Link className="rs-btn rs-btn--primary bo-btn-kecil" href={tautanCatat(k)} prefetch={false} aria-label={`Catat penyelesaian ${k.invoice_number}`}>
                        Catat
                      </Link>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
      <section aria-labelledby="judul-catatan" className="bo-bagian">
        <h2 id="judul-catatan">Catatan penyelesaian</h2>
        {menunggu === 0 ? null : (
          <p className="bo-bantu">
            {menunggu} catatan menunggu persetujuan. Catatan Anda sendiri hanya dapat diputuskan Keuangan lain.
          </p>
        )}
        {catatan === null && galat === null ? (
          <Card loading aria-label="Memuat catatan" />
        ) : catatan !== null && catatan.length === 0 ? (
          <p className="bo-bantu">Belum ada catatan penyelesaian.</p>
        ) : catatan === null ? null : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas">
              <caption className="bo-sr">Catatan penyelesaian</caption>
              <thead>
                <tr>
                  <th scope="col" className="rs-kol-lebar">
                    Dicatat
                  </th>
                  <th scope="col">Jenis kasus</th>
                  <th scope="col" className="rs-kol-lebar">
                    Invoice
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Pihak terkait
                  </th>
                  <th scope="col" className="bo-kanan rs-kol-lebar">
                    Nominal
                  </th>
                  <th scope="col">Status</th>
                  <th scope="col">
                    <span className="bo-sr">Aksi</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {catatan.map((c) => {
                  const s = labelPersetujuan(c.status);
                  return (
                    <tr key={c.id}>
                      <td className="bo-angka rs-kol-lebar">{formatWib(c.created_at)}</td>
                      <th scope="row" className="rs-sel-utama">
                        <span>
                          {c.reverses_id === null || c.reverses_id === undefined ? labelJenisKasus(c.case_kind) : `Pembalik: ${labelJenisKasus(c.case_kind)}`}
                        </span>
                        <RingkasPonsel
                          butir={[
                            {
                              label: "Invoice",
                              nilai:
                                c.company_legal_name === null || c.company_legal_name === undefined
                                  ? (c.invoice_number ?? "Tanpa invoice")
                                  : `${c.invoice_number ?? "Tanpa invoice"} · ${c.company_legal_name}`,
                              penuh: true,
                            },
                            { label: "Nominal", nilai: <span className="bo-angka">{formatRupiah(c.amount_idr)}</span> },
                            { label: "Pihak", nilai: labelPihak(c.counterparty_kind) },
                            { label: "Dicatat", nilai: formatWib(c.created_at), penuh: true },
                          ]}
                        />
                      </th>
                      <td className="rs-kol-lebar">
                        {c.invoice_number ?? "Tanpa invoice"}
                        {c.company_legal_name === null || c.company_legal_name === undefined ? null : <span className="bo-sub">{c.company_legal_name}</span>}
                      </td>
                      <td className="rs-kol-lebar">{labelPihak(c.counterparty_kind)}</td>
                      <td className="bo-kanan bo-angka rs-kol-lebar">{formatRupiah(c.amount_idr)}</td>
                      <td>
                        <div className="bo-penanda">
                          <Badge tone={s.tone}>{s.label}</Badge>
                          {c.reversal === null || c.reversal === undefined ? null : <Badge tone="neutral">Ada pembalik</Badge>}
                        </div>
                      </td>
                      <td className="bo-kanan">
                        <Link className="bo-tautan-baris" href={`/penyelesaian-kasus/${c.id}`} prefetch={false} aria-label={`Buka catatan ${formatWib(c.created_at)}`}>
                          Lihat
                          <Icon name="chevron_right" size={16} />
                        </Link>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </Halaman>
  );
}
