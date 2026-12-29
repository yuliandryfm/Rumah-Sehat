"use client";

import { Alert, Badge, Button, Card, Icon } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { formatWib } from "../../lib/keluhan/model.ts";
import { buatKlienPenyelesaian, type DetailCatatan, type Gagal, type KlienPenyelesaian } from "../../lib/penyelesaian/klien.ts";
import { labelJenisKasus, labelPersetujuan, labelPihak, periksaTeks } from "../../lib/penyelesaian/model.ts";
import { Halaman } from "../Halaman.tsx";
import { IsianBukti, IsianTeks } from "./bersama.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailCatatanPenyelesaianProps {
  readonly csrfToken: string;
  readonly noteId: string;
  /** Baru dicatat (dari formulir): tampilkan konfirmasi. */
  readonly baru: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienPenyelesaian;
}

/**
 * Detail catatan penyelesaian (US-1925 AC2–AC4): ringkasan (terenkripsi di server), bukti, keputusan Keuangan lain,
 * dan catatan pembalik untuk catatan Disetujui yang ternyata salah. Pencatat tidak dapat memutuskan catatannya
 * sendiri; tombolnya tidak tampil dan server tetap menolak (`3147`).
 */
export function DetailCatatanPenyelesaian({ csrfToken, noteId, baru, klien }: DetailCatatanPenyelesaianProps) {
  const api = useMemo(() => klien ?? buatKlienPenyelesaian(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<DetailCatatan | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(baru ? "Catatan tersimpan dan menunggu persetujuan Keuangan lain." : null);
  const [sibuk, setSibuk] = useState(false);
  const [bukaPembalik, setBukaPembalik] = useState(false);
  const [alasan, setAlasan] = useState("");
  const [bukti, setBukti] = useState<File | null>(null);
  const [galatPembalik, setGalatPembalik] = useState<{ alasan?: string; bukti?: string }>({});

  const muat = useCallback(async (): Promise<void> => {
    const h = await api.detailCatatan(noteId);
    if (!h.ok) setGalatMuat(h);
    else {
      setGalatMuat(null);
      setD(h.data);
    }
  }, [api, noteId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  const putuskan = async (setuju: boolean): Promise<void> => {
    if (sibuk) return;
    setSibuk(true);
    setGalat(null);
    const h = await api.putuskanCatatan(noteId, setuju);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setInfo(setuju ? "Catatan disetujui dan berlaku." : "Catatan ditolak.");
    await muat();
  };

  const balik = async (): Promise<void> => {
    if (sibuk) return;
    const g: { alasan?: string; bukti?: string } = {};
    const a = periksaTeks(alasan, "Tulis alasan koreksi.");
    if (a !== null) g.alasan = a;
    if (bukti === null) g.bukti = "Pilih berkas bukti koreksi (PDF, JPG, atau PNG).";
    setGalatPembalik(g);
    if (Object.keys(g).length > 0 || bukti === null) return;
    setSibuk(true);
    setGalat(null);
    const h = await api.balik(noteId, alasan.trim(), bukti);
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setBukaPembalik(false);
    setInfo("Catatan pembalik tersimpan dan menunggu persetujuan Keuangan lain.");
    await muat();
  };

  const bukaBukti = async (): Promise<void> => {
    const h = await api.bukaBukti(noteId);
    if (!h.ok) setGalat(h);
    else window.open(h.data.url, "_blank", "noopener,noreferrer");
  };

  const remah = (
    <>
      <Link href="/penyelesaian-kasus" prefetch={false}>
        Penyelesaian kasus
      </Link>
      <Icon name="chevron_right" size={16} />
      <span>Detail catatan</span>
    </>
  );
  if (d === null) {
    return (
      <Halaman judul="Detail catatan" remah={remah}>
        {galatMuat === null ? (
          <Card loading aria-label="Memuat catatan" />
        ) : (
          <Alert variant="danger" title="Catatan gagal dimuat">
            <PesanGalat galat={galatMuat} />
          </Alert>
        )}
      </Halaman>
    );
  }

  const c = d.note;
  const s = labelPersetujuan(c.status);
  const pembalik = c.reverses_id !== null && c.reverses_id !== undefined;
  const bisaPutuskan = c.status === "pending_approval" && !c.created_by_me;
  const bisaBalik = c.status === "approved" && !pembalik && (c.reversal === null || c.reversal === undefined);
  return (
    <Halaman
      judul={pembalik ? `Pembalik: ${labelJenisKasus(c.case_kind)}` : labelJenisKasus(c.case_kind)}
      remah={remah}
      sub={
        <div className="bo-penanda">
          <Badge tone={s.tone}>{s.label}</Badge>
          {c.reversal === null || c.reversal === undefined ? null : <Badge tone="neutral">{`Pembalik ${labelPersetujuan(c.reversal.status).label.toLowerCase()}`}</Badge>}
        </div>
      }
    >
      {info === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {info}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Permintaan tidak diproses">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <dl className="bo-dl">
        <dt>Dicatat</dt>
        <dd>
          {formatWib(c.created_at)}
          {c.created_by_me ? " oleh Anda" : ""}
        </dd>
        <dt>Invoice</dt>
        <dd>
          {c.invoice_number ?? "Tanpa invoice"}
          {c.company_legal_name === null || c.company_legal_name === undefined ? "" : ` · ${c.company_legal_name}`}
        </dd>
        <dt>Nominal</dt>
        <dd className="bo-angka">{formatRupiah(c.amount_idr)}</dd>
        <dt>Pihak terkait</dt>
        <dd>{labelPihak(c.counterparty_kind)}</dd>
        {c.decided_at === null || c.decided_at === undefined ? null : (
          <>
            <dt>Diputuskan</dt>
            <dd>
              {formatWib(c.decided_at)}
              {c.decided_by_me ? " oleh Anda" : ""}
            </dd>
          </>
        )}
        {pembalik ? (
          <>
            <dt>Membalik catatan</dt>
            <dd>
              <Link href={`/penyelesaian-kasus/${c.reverses_id ?? ""}`} prefetch={false}>
                Buka catatan asal
              </Link>
            </dd>
          </>
        ) : null}
        {c.reversal === null || c.reversal === undefined ? null : (
          <>
            <dt>Catatan pembalik</dt>
            <dd>
              <Link href={`/penyelesaian-kasus/${c.reversal.id}`} prefetch={false}>
                Buka catatan pembalik
              </Link>
            </dd>
          </>
        )}
        <dt>{pembalik ? "Alasan koreksi" : "Ringkasan"}</dt>
        <dd>{d.summary ?? "Ringkasan tidak dapat dibuka. Hubungi tim teknis."}</dd>
      </dl>
      <div className="bo-tombol-baris">
        <Button variant="secondary" onClick={() => void bukaBukti()}>
          <Icon name="download" size={18} />
          Buka bukti
        </Button>
        {bisaPutuskan ? (
          <>
            <Button variant="secondary" loading={sibuk} loadingLabel="Memproses..." onClick={() => void putuskan(false)}>
              Tolak
            </Button>
            <Button loading={sibuk} loadingLabel="Memproses..." onClick={() => void putuskan(true)}>
              Setujui
            </Button>
          </>
        ) : null}
        {bisaBalik && !bukaPembalik ? (
          <Button variant="secondary" onClick={() => { setBukaPembalik(true); }}>
            Buat catatan pembalik
          </Button>
        ) : null}
      </div>
      {c.status === "pending_approval" && c.created_by_me ? (
        <p className="bo-bantu">Anda yang mencatat ini, jadi persetujuannya oleh Keuangan lain.</p>
      ) : null}
      {bukaPembalik ? (
        <form
          className="bo-form-sempit bo-form"
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            void balik();
          }}
        >
          <h2>Catatan pembalik</h2>
          <p className="bo-bantu">Catatan yang sudah disetujui tidak diubah. Koreksi dicatat sebagai pembalik dan berlaku setelah disetujui Keuangan lain.</p>
          <IsianTeks label="Alasan koreksi" nilai={alasan} bantu="Apa yang salah pada catatan asal. Disimpan terenkripsi." galat={galatPembalik.alasan} onUbah={setAlasan} />
          <IsianBukti label="Bukti koreksi" galat={galatPembalik.bukti} berkas={bukti} onPilih={setBukti} />
          <div className="bo-tombol-baris">
            <Button variant="secondary" type="button" onClick={() => { setBukaPembalik(false); }}>
              Batal
            </Button>
            <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
              Simpan pembalik
            </Button>
          </div>
        </form>
      ) : null}
    </Halaman>
  );
}
