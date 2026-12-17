"use client";

import { Alert, Badge, Button, Card } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { buatKlienPesananKorporat, type Gagal, type KlienPesananKorporat, type PesananKorporat } from "../../lib/pesanan-korporat/klien.ts";
import {
  STATUS_PESANAN,
  formatJadwal,
  keteranganIntegrasi,
  labelStatusPesanan,
  penandaPenerusan,
  penandaTindakLanjut,
  rutePesanan,
  type StatusPesanan,
} from "../../lib/pesanan-korporat/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";

export interface DaftarPesananKorporatProps {
  readonly csrfToken: string;
  /** Saringan awal dari `?status` (mis. `paid_awaiting_schedule` = antrean penjadwalan); kosong = semua status. */
  readonly status?: StatusPesanan;
  /** Hanya untuk test. */
  readonly klien?: KlienPesananKorporat;
}

/**
 * Pesanan korporat semua perusahaan untuk Layanan Pelanggan (US-1911 AC1, layar penjadwalan TD-738), terbaru dulu.
 * Kolom "Penerusan ke klinik" menandai pesanan yang klinik pelaksananya tidak berintegrasi Aktif: pesanan itu tidak
 * diteruskan otomatis ke sistem klinik (TD-740(f)), dan pesanan yang pesannya tidak diterima klinik sebagai "Perlu tindak
 * lanjut" (US-1917 AC2, TD-740(a)). Tanpa harga, invoice, dan data peserta. Otorisasi di API Rust.
 */
export function DaftarPesananKorporat({ csrfToken, status: awal, klien }: DaftarPesananKorporatProps) {
  const api = useMemo(() => klien ?? buatKlienPesananKorporat(csrfToken), [klien, csrfToken]);
  const [status, setStatus] = useState<StatusPesanan | "">(awal ?? "");
  const [item, setItem] = useState<readonly PesananKorporat[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const idStatus = useId();
  /** Jawaban terlambat (saringan sudah berganti) dibuang, bukan menimpa daftar. */
  const urutan = useRef(0);

  const muat = useCallback(
    async (filter: StatusPesanan | "", cursor?: string) => {
      const nomor = cursor === undefined ? ++urutan.current : urutan.current;
      const h = await api.daftar(filter === "" ? undefined : filter, cursor);
      if (nomor !== urutan.current) return;
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    setItem(null);
    void muat(status);
  }, [muat, status]);

  const tanpaIntegrasi = item?.filter((i) => !i.partner_integration.forwarded_automatically).length ?? 0;
  const perluTindakLanjut = item?.filter((i) => penandaTindakLanjut(i.forwarding_issue) !== null).length ?? 0;

  return (
    <Halaman
      judul="Pesanan korporat"
      bantu={
        <>
          Pesanan semua perusahaan, terbaru di atas. Pesanan berstatus Lunas, menunggu jadwal dijadwalkan dari halaman pesanan. Pesanan ke klinik yang
          integrasinya tidak Aktif atau belum dikonfigurasi tidak diteruskan otomatis ke sistem klinik. Waktu dibuat dalam WIB; jadwal dalam zona waktu lokasi.
        </>
      }
    >
      <div className="bo-filter-baris">
        <div className="rs-field bo-filter">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select
            id={idStatus}
            className="rs-field__input"
            value={status}
            onChange={(e) => {
              setStatus(e.target.value as StatusPesanan | "");
            }}
          >
            <option value="">Semua status</option>
            {STATUS_PESANAN.map((s) => (
              <option key={s} value={s}>
                {labelStatusPesanan(s).label}
              </option>
            ))}
          </select>
        </div>
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar pesanan gagal dimuat">
          {galat.pesan}
        </Alert>
      )}
      {perluTindakLanjut > 0 ? (
        <Alert variant="warning" title="Ada pesanan yang perlu tindak lanjut">
          {`${String(perluTindakLanjut)} pesanan di daftar ini belum diterima sistem klinik. Buka pesanannya, hubungi klinik, lalu ubah jadwal atau minta Keuangan mengajukan penutupan manual bila klinik tidak dapat melaksanakan.`}
        </Alert>
      ) : null}
      {tanpaIntegrasi > 0 ? (
        <Alert variant="warning" title="Ada pesanan yang tidak diteruskan otomatis">
          {`${String(tanpaIntegrasi)} pesanan di daftar ini dilaksanakan klinik yang integrasinya tidak Aktif atau belum dikonfigurasi. Pesanan dan jadwalnya tidak diteruskan otomatis ke sistem klinik; hubungi klinik secara manual dan kirimkan daftar peserta.`}
        </Alert>
      ) : null}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat pesanan" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>{status === "" ? "Belum ada pesanan" : "Tidak ada pesanan dengan status ini"}</h2>
          <p>{status === "" ? "Pesanan muncul setelah HR perusahaan mengonfirmasi pesanan." : "Pilih status lain atau Semua status."}</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel">
            <caption className="bo-sr">Pesanan korporat semua perusahaan</caption>
            <thead>
              <tr>
                <th scope="col">Perusahaan dan paket</th>
                <th scope="col">Klinik pelaksana</th>
                <th scope="col">Penerusan ke klinik</th>
                <th scope="col" className="bo-kanan">
                  Peserta
                </th>
                <th scope="col">Jadwal</th>
                <th scope="col">Status</th>
              </tr>
            </thead>
            <tbody>
              {item.map((i) => {
                const s = labelStatusPesanan(i.status);
                const p = penandaPenerusan(i.partner_integration.forwarded_automatically);
                const t = penandaTindakLanjut(i.forwarding_issue);
                return (
                  <tr key={i.corporate_order_id}>
                    <th scope="row">
                      <Link href={rutePesanan(i.corporate_order_id)} prefetch={false}>
                        {i.company_legal_name}
                      </Link>
                      <span className="bo-sub">
                        {i.service_name} · dibuat {formatWib(i.created_at)}
                      </span>
                    </th>
                    <td>{i.partner_name}</td>
                    <td>
                      {t === null ? (
                        <>
                          <Badge tone={p.tone}>{p.label}</Badge>
                          <span className="bo-sub">{keteranganIntegrasi(i.partner_integration)}</span>
                        </>
                      ) : (
                        <>
                          <Badge tone="danger">{t.label}</Badge>
                          <span className="bo-sub">{t.keterangan}</span>
                        </>
                      )}
                    </td>
                    <td className="bo-kanan bo-angka">{i.participant_count}</td>
                    <td>
                      {i.schedule_starts_at === null || i.schedule_starts_at === undefined
                        ? "-"
                        : formatJadwal(i.schedule_starts_at, i.schedule_time_zone ?? "")}
                    </td>
                    <td>
                      <Badge tone={s.tone}>{s.label}</Badge>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {berikut === null ? null : (
            <Button variant="secondary" onClick={() => void muat(status, berikut)}>
              Muat lebih banyak
            </Button>
          )}
        </div>
      )}
    </Halaman>
  );
}
