"use client";

import { Alert, Badge, Button, Card, Icon } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import { formatWib } from "../../lib/keluhan/model.ts";
import { labelStatusPesanan } from "../../lib/mutasi/model.ts";
import { buatKlienPenyelesaian, type DetailPenutupan as Detail, type Gagal, type KlienPenyelesaian } from "../../lib/penyelesaian/klien.ts";
import { labelPersetujuan } from "../../lib/penyelesaian/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailPenutupanProps {
  readonly csrfToken: string;
  readonly closureId: string;
  readonly baru: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienPenyelesaian;
}

/**
 * Detail pengajuan penutupan manual (US-1925 AC6–AC8): Keuangan lain menyetujui atau menolak. Setuju menutup pesanan
 * (Ditutup manual), invoice tetap Lunas, klinik dan HR diberi tahu. Server menolak bila status pesanan berubah sejak
 * diajukan (`3156`) atau pemutus = pengaju (`3147`).
 */
export function DetailPenutupan({ csrfToken, closureId, baru, klien }: DetailPenutupanProps) {
  const api = useMemo(() => klien ?? buatKlienPenyelesaian(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Detail | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(baru ? "Pengajuan terkirim dan menunggu persetujuan Keuangan lain." : null);
  const [sibuk, setSibuk] = useState(false);

  const muat = useCallback(async (): Promise<void> => {
    const h = await api.detailPenutupan(closureId);
    if (!h.ok) setGalatMuat(h);
    else {
      setGalatMuat(null);
      setD(h.data);
    }
  }, [api, closureId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const putuskan = async (setuju: boolean): Promise<void> => {
    if (sibuk) return;
    setSibuk(true);
    setGalat(null);
    const h = await api.putuskanPenutupan(closureId, setuju);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      await muat();
      return;
    }
    setInfo(setuju ? "Pesanan ditutup manual. Invoice tetap Lunas; klinik dan HR diberi tahu." : "Pengajuan ditolak. Pesanan tidak berubah.");
    await muat();
  };

  const remah = (
    <>
      <Link href="/penutupan-pesanan" prefetch={false}>
        Penutupan pesanan
      </Link>
      <Icon name="chevron_right" size={16} />
      <span>Detail pengajuan</span>
    </>
  );
  if (d === null) {
    return (
      <Halaman judul="Detail pengajuan" remah={remah}>
        {galatMuat === null ? (
          <Card loading aria-label="Memuat pengajuan" />
        ) : (
          <Alert variant="danger" title="Pengajuan gagal dimuat">
            <PesanGalat galat={galatMuat} />
          </Alert>
        )}
      </Halaman>
    );
  }

  const p = d.closure;
  const s = labelPersetujuan(p.status);
  const dari = labelStatusPesanan(p.from_status);
  const kini = labelStatusPesanan(p.order_status);
  const bisaPutuskan = p.status === "pending_approval" && !p.requested_by_me;
  const berubah = p.status === "pending_approval" && p.order_status !== p.from_status;
  return (
    <Halaman
      judul={`Penutupan ${p.invoice_number ?? "pesanan"}`}
      remah={remah}
      sub={
        <div className="bo-penanda">
          <Badge tone={s.tone}>{s.label}</Badge>
        </div>
      }
    >
      {info === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {info}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Keputusan tidak diproses">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {berubah ? (
        <Alert variant="warning" title="Status pesanan sudah berubah">
          Pesanan kini {kini.label}, berbeda dari saat diajukan. Pengajuan ini tidak dapat disetujui; tolak lalu ajukan ulang bila masih perlu.
        </Alert>
      ) : null}
      <dl className="bo-dl">
        <dt>Diajukan</dt>
        <dd>
          {formatWib(p.created_at)}
          {p.requested_by_me ? " oleh Anda" : ""}
        </dd>
        <dt>Perusahaan</dt>
        <dd>{p.company_legal_name ?? "-"}</dd>
        <dt>Status saat diajukan</dt>
        <dd>
          <Badge tone={dari.tone}>{dari.label}</Badge>
        </dd>
        <dt>Status pesanan kini</dt>
        <dd>
          <Badge tone={kini.tone}>{kini.label}</Badge>
        </dd>
        {p.manual_settlement_note_id === null || p.manual_settlement_note_id === undefined ? null : (
          <>
            <dt>Catatan penyelesaian</dt>
            <dd>
              <Link href={`/penyelesaian-kasus/${p.manual_settlement_note_id}`} prefetch={false}>
                Buka catatan penyelesaian
              </Link>
            </dd>
          </>
        )}
        {p.decided_at === null || p.decided_at === undefined ? null : (
          <>
            <dt>Diputuskan</dt>
            <dd>
              {formatWib(p.decided_at)}
              {p.decided_by_me ? " oleh Anda" : ""}
            </dd>
          </>
        )}
        <dt>Alasan</dt>
        <dd>{d.reason ?? "Alasan tidak dapat dibuka. Hubungi tim teknis."}</dd>
      </dl>
      {bisaPutuskan ? (
        <div className="bo-tombol-baris">
          <Button variant="secondary" loading={sibuk} loadingLabel="Memproses..." onClick={() => void putuskan(false)}>
            Tolak
          </Button>
          <Button loading={sibuk} loadingLabel="Memproses..." disabled={berubah} onClick={() => void putuskan(true)}>
            Setujui dan tutup pesanan
          </Button>
        </div>
      ) : null}
      {p.status === "pending_approval" && p.requested_by_me ? (
        <p className="bo-bantu">Anda yang mengajukan ini, jadi persetujuannya oleh Keuangan lain.</p>
      ) : null}
    </Halaman>
  );
}
