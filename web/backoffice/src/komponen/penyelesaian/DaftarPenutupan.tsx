"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useEffect, useMemo, useState } from "react";
import { formatWib } from "../../lib/keluhan/model.ts";
import { labelStatusPesanan } from "../../lib/mutasi/model.ts";
import { buatKlienPenyelesaian, type Gagal, type KlienPenyelesaian, type Penutupan } from "../../lib/penyelesaian/klien.ts";
import { labelPersetujuan, periksaTeks } from "../../lib/penyelesaian/model.ts";
import { Halaman } from "../Halaman.tsx";
import { IsianTeks } from "./bersama.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarPenutupanProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPenyelesaian;
  /** Hanya untuk test: dipanggil dengan ID pengajuan baru (bawaan: pindah ke detail). */
  readonly onTerkirim?: (id: string) => void;
}

type Isian = "invoice_number" | "reason" | "manual_settlement_note_id";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * Penutupan manual pesanan korporat (US-1925 AC5–AC8, `[USER]` Q5 = A): pesanan Lunas, menunggu jadwal atau Terjadwal
 * yang tidak dapat dilaksanakan ditutup tanpa refund dari aplikasi. Pengajuan berlaku setelah disetujui Keuangan lain;
 * invoice tetap Lunas. Otorisasi (hanya Keuangan) tetap di API Rust.
 */
export function DaftarPenutupan({ csrfToken, klien, onTerkirim }: DaftarPenutupanProps) {
  const api = useMemo(() => klien ?? buatKlienPenyelesaian(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const [item, setItem] = useState<readonly Penutupan[] | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [invoice, setInvoice] = useState("");
  const [alasan, setAlasan] = useState("");
  const [catatan, setCatatan] = useState("");
  const [galatIsian, setGalatIsian] = useState<Partial<Record<Isian, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  useEffect(() => {
    void api.daftarPenutupan().then((h) => {
      if (h.ok) setItem(h.data);
      else setGalatMuat(h);
    });
  }, [api]);

  const kirim = async (): Promise<void> => {
    if (sibuk) return;
    const g: Partial<Record<Isian, string>> = {};
    if (invoice.trim() === "") g.invoice_number = "Isi nomor invoice pesanan yang ditutup.";
    const a = periksaTeks(alasan, "Tulis alasan penutupan.");
    if (a !== null) g.reason = a;
    if (catatan.trim() !== "" && !UUID.test(catatan.trim())) g.manual_settlement_note_id = "Salin ID catatan penyelesaian dari halaman detailnya, atau kosongkan.";
    setGalatIsian(g);
    setGalat(null);
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    const h = await api.ajukanPenutupan({
      invoice_number: invoice.trim(),
      reason: alasan.trim(),
      manual_settlement_note_id: catatan.trim() === "" ? null : catatan.trim(),
    });
    setSibuk(false);
    if (!h.ok) {
      const dariServer: Partial<Record<Isian, string>> = {};
      // Invoice yang tidak ada dijawab API 422 per isian (`invoice_number`, kode `not_found`, TD-2505), bukan 404;
      // pesannya dari server tampil di bawah isian Nomor invoice.
      for (const e of h.isian) if (e.field in { invoice_number: 1, reason: 1, manual_settlement_note_id: 1 }) dariServer[e.field as Isian] ??= e.message;
      setGalatIsian(dariServer);
      setGalat(h);
      return;
    }
    if (onTerkirim !== undefined) onTerkirim(h.data.id);
    else router.push(`/penutupan-pesanan/${h.data.id}?baru=1`);
  };

  return (
    <Halaman
      judul="Penutupan manual pesanan"
      remah={<span>Keuangan</span>}
      bantu="Untuk pesanan Lunas yang tidak dapat dilaksanakan dan sudah diselesaikan di luar aplikasi. Pesanan menjadi Ditutup manual setelah disetujui Keuangan lain; invoice tetap Lunas dan tidak ada refund dari aplikasi. Waktu dalam WIB."
    >
      <form
        className="bo-form-sempit bo-form"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        <h2>Ajukan penutupan</h2>
        {galat === null ? null : (
          <Alert variant="danger" title={galat.kode === RC.penutupanMenunggu ? "Sudah ada pengajuan" : "Pengajuan belum terkirim"}>
            <PesanGalat galat={galat} />
          </Alert>
        )}
        <div className="bo-grid-2">
          <TextField
            label="Nomor invoice"
            value={invoice}
            maxLength={40}
            onChange={(e) => { setInvoice(e.target.value); }}
            hint="Invoice pesanan yang ditutup."
            {...(galatIsian.invoice_number === undefined ? {} : { error: galatIsian.invoice_number })}
          />
          <TextField
            label="ID catatan penyelesaian (opsional)"
            value={catatan}
            maxLength={36}
            autoComplete="off"
            onChange={(e) => { setCatatan(e.target.value); }}
            hint="Bila penyelesaian dananya sudah dicatat."
            {...(galatIsian.manual_settlement_note_id === undefined ? {} : { error: galatIsian.manual_settlement_note_id })}
          />
        </div>
        <IsianTeks
          label="Alasan penutupan"
          nilai={alasan}
          bantu="Mengapa pesanan tidak dilaksanakan dan apa yang disepakati. Disimpan terenkripsi, tidak dikirim ke perusahaan."
          galat={galatIsian.reason}
          onUbah={setAlasan}
        />
        <div className="bo-tombol-baris">
          <Button type="submit" loading={sibuk} loadingLabel="Mengirim...">
            Ajukan untuk persetujuan
          </Button>
        </div>
      </form>
      <section aria-labelledby="judul-pengajuan" className="bo-bagian">
        <h2 id="judul-pengajuan">Pengajuan penutupan</h2>
        {galatMuat === null ? null : (
          <Alert variant="danger" title="Daftar gagal dimuat">
            <PesanGalat galat={galatMuat} />
          </Alert>
        )}
        {item === null && galatMuat === null ? (
          <Card loading aria-label="Memuat pengajuan" />
        ) : item !== null && item.length === 0 ? (
          <p className="bo-bantu">Belum ada pengajuan penutupan.</p>
        ) : item === null ? null : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah bo-tabel--lihat-kanan">
              <caption className="bo-sr">Pengajuan penutupan</caption>
              <thead>
                <tr>
                  <th scope="col" className="rs-kol-lebar">
                    Diajukan
                  </th>
                  <th scope="col">Invoice</th>
                  <th scope="col" className="rs-kol-lebar">
                    Status pesanan
                  </th>
                  <th scope="col">Pengajuan</th>
                  <th scope="col">
                    <span className="bo-sr">Aksi</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {item.map((p) => {
                  const s = labelPersetujuan(p.status);
                  const o = labelStatusPesanan(p.order_status);
                  return (
                    <tr key={p.id}>
                      <td className="bo-angka rs-kol-lebar">{formatWib(p.created_at)}</td>
                      <th scope="row" className="bo-sel-ref rs-sel-utama">
                        {p.invoice_number ?? "-"}
                        {p.company_legal_name === null || p.company_legal_name === undefined ? null : <span className="bo-sub">{p.company_legal_name}</span>}
                        <RingkasPonsel
                          butir={[
                            { label: "Status pesanan", nilai: <Badge tone={o.tone}>{o.label}</Badge>, penuh: true },
                            { label: "Diajukan", nilai: formatWib(p.created_at), penuh: true },
                          ]}
                        />
                      </th>
                      <td className="rs-kol-lebar">
                        <Badge tone={o.tone}>{o.label}</Badge>
                      </td>
                      <td className="rs-sel-status">
                        <Badge tone={s.tone}>{s.label}</Badge>
                      </td>
                      <td className="bo-kanan rs-sel-aksi">
                        <Link className="bo-tautan-baris" href={`/penutupan-pesanan/${p.id}`} prefetch={false} aria-label={`Buka pengajuan ${p.invoice_number ?? p.id}`}>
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
