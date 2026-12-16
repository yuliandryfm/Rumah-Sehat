"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, PageHeader, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienTagihan, type Gagal, type HasilSimulasi, type KlienTagihan, type SimulasiBayar } from "../../lib/tagihan/klien.ts";
import { ruteInvoice } from "../../lib/tagihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { labelStatusBayar } from "./PembayaranInvoice.tsx";

export interface SimulasiPembayaranProps {
  readonly csrfToken: string;
  /** Referensi pembayaran `KP-` dari URL (sudah diperiksa bentuknya). */
  readonly referensi: string;
  /** Hanya untuk test. */
  readonly klien?: KlienTagihan;
  readonly arahkan?: (url: string) => void;
}

const PILIHAN: readonly { hasil: HasilSimulasi; label: string; varian: "primary" | "secondary" | "destructive" }[] = [
  { hasil: "paid", label: "Simulasikan pembayaran berhasil", varian: "primary" },
  { hasil: "failed", label: "Simulasikan pembayaran gagal", varian: "secondary" },
  { hasil: "expired", label: "Simulasikan batas waktu habis", varian: "secondary" },
];

/** Pesan hasil per kode; isi galat mentah tidak pernah ditampilkan. */
const PESAN_KODE: Readonly<Record<string, string>> = {
  [RC.konflikStatus]: "Pembayaran ini tidak lagi menunggu (sudah dibayar, gagal, atau kedaluwarsa). Kembali ke invoice untuk melihat statusnya.",
  [RC.gatewayTimeout]: "Pemeriksaan status pembayaran tidak menjawab tepat waktu. Coba lagi.",
  [RC.gatewayGagal]: "Pemeriksaan status pembayaran gagal. Coba lagi nanti.",
};

/**
 * Halaman bayar DOKU tiruan untuk demo (KEPUTUSAN-1773, CR-057 Paket 3). Berlabel SIMULASI di judul, penanda, dan setiap
 * tombol: tidak ada uang yang berpindah. Pilihan hasil dijalankan server lewat notifikasi bertanda tangan dan cek status
 * yang sama dengan payment gateway sungguhan, jadi invoice hanya Lunas bila pembayaran berhasil terkonfirmasi. Di luar
 * mode simulasi server menjawab 404 sehingga halaman tampil "Data tidak ditemukan".
 */
export function SimulasiPembayaran({ csrfToken, referensi, klien, arahkan }: SimulasiPembayaranProps) {
  const api = useMemo(() => klien ?? buatKlienTagihan(csrfToken), [klien, csrfToken]);
  const [data, setData] = useState<SimulasiBayar | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memproses, setMemproses] = useState<HasilSimulasi | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);

  useEffect(() => {
    void (async () => {
      setData(null);
      setGalat(null);
      const h = await api.simulasi(referensi);
      if (h.ok) setData(h.data);
      else setGalat(h);
    })();
  }, [api, referensi]);

  const jalankan = async (hasil: HasilSimulasi): Promise<void> => {
    setMemproses(hasil);
    setGalatAksi(null);
    const h = await api.hasilSimulasi(referensi, hasil);
    setMemproses(null);
    if (h.ok) setData(h.data);
    else if (adalahGalatAkses(h)) setGalat(h);
    else setGalatAksi(h);
  };

  if (adalahGalatAkses(galat)) return <GalatAkses galat={galat} {...(arahkan === undefined ? {} : { arahkan })} />;

  const kembaliDaftar = (
    <p className="kp-tautan-kembali">
      <Link href="/tagihan" prefetch={false}>
        Kembali ke daftar tagihan
      </Link>
    </p>
  );

  if (galat?.status === 404) {
    return (
      <section aria-labelledby="judul-tidak-ditemukan" className="kp-halaman">
        <PageHeader title="Data tidak ditemukan" titleId="judul-tidak-ditemukan" description="Halaman atau data ini tidak tersedia untuk akun Anda." />
        {kembaliDaftar}
      </section>
    );
  }

  const penanda = (
    <Alert variant="warning" title="SIMULASI: bukan halaman pembayaran sungguhan">
      Halaman ini hanya untuk demo. Tidak ada uang yang berpindah. Pilih hasil pembayaran untuk melihat bagaimana invoice diperbarui.
    </Alert>
  );

  if (data === null) {
    return (
      <section aria-labelledby="judul-simulasi" className="kp-halaman">
        <PageHeader title="Simulasi pembayaran" titleId="judul-simulasi" />
        {penanda}
        {galat === null ? (
          <Skeleton lines={4} />
        ) : (
          <Alert variant="danger" title="Rincian pembayaran tidak dapat dimuat">
            {galat.pesan}
          </Alert>
        )}
        {kembaliDaftar}
      </section>
    );
  }

  const p = data.attempt;
  const menunggu = p.status === "instruction_issued";
  return (
    <section aria-labelledby="judul-simulasi" className="kp-halaman">
      <PageHeader
        title="Simulasi pembayaran"
        titleId="judul-simulasi"
        badge={
          <p className="kp-baris-status">
            <Badge tone="warning">SIMULASI</Badge>
          </p>
        }
      />
      {penanda}
      <section aria-labelledby="judul-rincian-simulasi" className="kp-panel">
        <h2 id="judul-rincian-simulasi">Rincian pembayaran</h2>
        <dl className="kp-profil">
          <dt>Invoice</dt>
          <dd>
            <Link href={ruteInvoice(data.b2b_invoice_id)}>{data.invoice_number}</Link>
          </dd>
          <dt>Referensi pembayaran</dt>
          <dd>{data.gateway_order_ref}</dd>
          <dt>Metode</dt>
          <dd>{p.method_code}</dd>
          <dt>Total invoice</dt>
          <dd>{formatRupiah(p.invoice_amount_idr)}</dd>
          <dt>Biaya layanan pembayaran</dt>
          <dd>{formatRupiah(p.fee_idr)}</dd>
          <dt>Total dibayar</dt>
          <dd>
            <strong>{formatRupiah(p.amount_idr)}</strong>
          </dd>
          <dt>Bayar sebelum</dt>
          <dd>{formatWib(p.expires_at)}</dd>
          <dt>Status pembayaran</dt>
          <dd>{labelStatusBayar(p)}</dd>
        </dl>
      </section>
      {galatAksi === null ? null : (
        <Alert variant="danger" title="Hasil simulasi belum dapat diterapkan">
          {(galatAksi.kode === null ? undefined : PESAN_KODE[galatAksi.kode]) ?? galatAksi.pesan}
        </Alert>
      )}
      {menunggu ? (
        <section aria-labelledby="judul-pilih-hasil" className="kp-panel">
          <h2 id="judul-pilih-hasil">Pilih hasil pembayaran (SIMULASI)</h2>
          <p>Hasil diproses seperti pemberitahuan dari payment gateway. Invoice menjadi Lunas hanya bila pembayaran berhasil.</p>
          <div className="kp-baris-aksi">
            {PILIHAN.map((x) => (
              <Button
                key={x.hasil}
                variant={x.varian}
                onClick={() => void jalankan(x.hasil)}
                disabled={memproses !== null && memproses !== x.hasil}
                loading={memproses === x.hasil}
                loadingLabel="Memproses simulasi..."
              >
                {x.label}
              </Button>
            ))}
          </div>
        </section>
      ) : (
        <Alert variant={p.status === "captured" ? "success" : "info"} title={labelStatusBayar(p)}>
          {p.status === "captured"
            ? "Pembayaran simulasi diterima dan invoice berstatus Lunas."
            : "Pembayaran ini tidak lagi menunggu. Pilih metode lagi di halaman invoice untuk membuat pembayaran baru."}
        </Alert>
      )}
      <p className="kp-tautan-kembali">
        <Link href={ruteInvoice(data.b2b_invoice_id)} prefetch={false}>
          Kembali ke invoice {data.invoice_number}
        </Link>
      </p>
    </section>
  );
}
