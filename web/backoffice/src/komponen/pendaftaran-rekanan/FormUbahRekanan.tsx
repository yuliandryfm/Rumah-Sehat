"use client";

import { Alert, Badge, Button, Card, Icon } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RC } from "@rs/api-client";
import { buatKlienPendaftaranRekanan, type DetailPendaftaran, type Gagal, type KlienPendaftaranRekanan } from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  isianDariDetail,
  labelJenis,
  statusRekanan,
  tanpaPerubahan,
  validasiDataRekanan,
  type GalatIsianForm,
  type IsianDataRekanan,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { Halaman } from "../Halaman.tsx";
import { BagianDataRekanan } from "./BagianDataRekanan.tsx";

export interface FormUbahRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

type Pemberitahuan = { readonly jenis: "galat"; readonly g: Gagal } | { readonly jenis: "sama" } | null;

/**
 * Ubah data pendaftaran rekanan oleh Verifikator (TD-656): nama, jenis, alamat, zona waktu, dan sumber sistem, dengan
 * bagian dan aturan yang sama dengan formulir daftar. Hanya selama rekanan Menunggu verifikasi; dokumen izin dan
 * rekening tidak diubah di sini. Data yang sudah diubah Verifikator lain sejak halaman dibuka ditolak server (`3504`)
 * dan ditawarkan muat ulang. Isian tidak pernah dicatat ke console.
 */
export function FormUbahRekanan({ csrfToken, partnerId, klien }: FormUbahRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const ringkasan = useRef<HTMLDivElement>(null);
  const [d, setD] = useState<DetailPendaftaran | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [awal, setAwal] = useState<IsianDataRekanan | null>(null);
  const [isian, setIsian] = useState<IsianDataRekanan | null>(null);
  const [gi, setGi] = useState<GalatIsianForm>({});
  const [info, setInfo] = useState<Pemberitahuan>(null);
  const [sibuk, setSibuk] = useState(false);

  const muat = useCallback(async () => {
    setGalatMuat(null);
    const h = await api.detail(partnerId);
    if (!h.ok) {
      setGalatMuat(h);
      return;
    }
    const x = isianDariDetail(h.data);
    setD(h.data);
    setAwal(x);
    setIsian(x);
    setGi({});
  }, [api, partnerId]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const ubah = <K extends keyof IsianDataRekanan>(k: K, v: IsianDataRekanan[K]) => {
    setIsian((l) => (l === null ? l : { ...l, [k]: v }));
    setGi((l) => Object.fromEntries(Object.entries(l).filter(([kunci]) => kunci !== k)));
    setInfo((l) => (l?.jenis === "sama" ? null : l));
  };

  const kirim = async () => {
    if (sibuk || d === null || awal === null || isian === null) return;
    setInfo(null);
    const g = validasiDataRekanan(isian);
    setGi(g);
    if (Object.keys(g).length > 0) {
      ringkasan.current?.focus();
      return;
    }
    if (isian.partner_type === "" || isian.system_source === "") return;
    if (tanpaPerubahan(awal, isian)) {
      setInfo({ jenis: "sama" });
      ringkasan.current?.focus();
      return;
    }
    setSibuk(true);
    const t = (v: string) => (v.trim() === "" ? null : v.trim());
    const h = await api.ubah(partnerId, {
      legal_name: isian.legal_name.trim(),
      display_name: isian.display_name.trim(),
      partner_type: isian.partner_type,
      also_outlet: isian.partner_type === "clinic" && isian.also_outlet,
      address_line: isian.address_line.trim(),
      province_name: isian.province_name.trim(),
      city_name: isian.city_name.trim(),
      postal_code: t(isian.postal_code),
      time_zone: isian.time_zone,
      system_source: isian.system_source,
      data_version: d.data_version,
    });
    setSibuk(false);
    if (h.ok) {
      router.push(`/pendaftaran-rekanan/${partnerId}?diubah=1`);
      return;
    }
    const dariServer: Record<string, string> = {};
    for (const e of h.isian) dariServer[e.field] = e.message;
    setGi(dariServer);
    setInfo({ jenis: "galat", g: h });
    ringkasan.current?.focus();
  };

  const remah = (
    <>
      <Link href="/pendaftaran-rekanan" prefetch={false}>
        Pendaftaran rekanan
      </Link>
      <Icon name="chevron_right" size={16} />
      {d === null ? (
        <span>Detail rekanan</span>
      ) : (
        <Link href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
          {d.display_name}
        </Link>
      )}
    </>
  );

  if (d === null || isian === null) {
    return (
      <Halaman judul="Ubah data rekanan" remah={remah}>
        {galatMuat === null ? (
          <Card loading aria-label="Memuat data rekanan" />
        ) : (
          <Alert variant="danger" title="Data rekanan gagal dimuat">
            {galatMuat.pesan}
          </Alert>
        )}
      </Halaman>
    );
  }

  const st = statusRekanan(d.lifecycle_status);
  const sub = (
    <>
      <Badge tone={st.tone}>{st.label}</Badge>
      <span>{labelJenis(d.partner_type)}</span>
    </>
  );

  if (d.lifecycle_status !== "pending_verification") {
    return (
      <Halaman judul="Ubah data rekanan" remah={remah} sub={sub}>
        <Alert variant="info" title="Data rekanan tidak dapat diubah">
          Data hanya dapat diubah selama rekanan Menunggu verifikasi. Rekanan ini berstatus {st.label}.
        </Alert>
        <div>
          <Link className="rs-btn rs-btn--secondary" href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
            Kembali ke detail rekanan
          </Link>
        </div>
      </Halaman>
    );
  }

  const disetujui = d.license_documents.filter((x) => x.review_status === "approved").length;
  const jumlahGalat = Object.keys(gi).length;
  const berubah = info?.jenis === "galat" && info.g.kode === RC.dataRekananBerubah;

  return (
    <Halaman
      judul="Ubah data rekanan"
      remah={remah}
      sub={sub}
      bantu="Perbaiki data pendaftaran sebelum rekanan diverifikasi. Dokumen izin dan rekening penerima tidak berubah di sini."
    >
      <form
        className="bo-form bo-form-rekanan"
        noValidate
        aria-label="Formulir ubah data rekanan"
        onSubmit={(e) => {
          e.preventDefault();
          void kirim();
        }}
      >
        <div ref={ringkasan} tabIndex={-1} className="bo-fokus-ringkas">
          {info?.jenis === "galat" ? (
            <Alert variant="danger" title={berubah ? "Data rekanan sudah berubah" : "Perubahan belum tersimpan"}>
              <p>{info.g.pesan}</p>
              {berubah ? (
                <div>
                  <Button variant="secondary" type="button" onClick={() => void muat().then(() => { setInfo(null); })}>
                    Muat data terbaru
                  </Button>
                </div>
              ) : null}
            </Alert>
          ) : null}
          {info?.jenis === "sama" ? (
            <Alert variant="info" title="Belum ada perubahan">
              Ubah sedikitnya satu isian, atau kembali ke detail rekanan.
            </Alert>
          ) : null}
          {info === null && jumlahGalat > 0 ? (
            <Alert variant="danger" title="Periksa isian yang ditandai">
              {`${String(jumlahGalat)} isian perlu diperbaiki sebelum disimpan.`}
            </Alert>
          ) : null}
        </div>

        {disetujui > 0 ? (
          <Alert variant="warning" title={`${String(disetujui)} dokumen izin sudah disetujui`}>
            Bila nama badan usaha atau jenis rekanan berubah, pastikan dokumen yang sudah disetujui tetap sesuai sebelum memverifikasi rekanan.
          </Alert>
        ) : null}

        <BagianDataRekanan isian={isian} galat={gi} ubah={ubah} idAwalan="ubah" />

        <div className="bo-tombol-baris">
          <Link className="rs-btn rs-btn--secondary" href={`/pendaftaran-rekanan/${partnerId}`} prefetch={false}>
            Batal
          </Link>
          <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
            Simpan perubahan
          </Button>
        </div>
      </form>
    </Halaman>
  );
}
