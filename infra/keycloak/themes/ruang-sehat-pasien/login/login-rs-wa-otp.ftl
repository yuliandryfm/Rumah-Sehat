<#import "template.ftl" as layout>
<#-- Halaman kode WhatsApp realm pasien (autentikator rs-wa-otp-form, ADR-032 butir 3; CR-048 B48-T3, tampilan minimal
     B48-T6). Tata letak keycloak.v2 (template.ftl induk), ID dan nama isian sama dengan tema ruang-sehat-korporat
     (kc-rs-wa-otp-form, otp, kc-login, kc-rs-wa-resend) sehingga keycloak-check dan E2E memakai pemilih yang sama.
     Petunjuk nomor hanya empat digit terakhir (rsWaHint). Satu blok umpan balik: galat role=alert, info role=status.
     Teks DRAF (TD-452): diganti teks final desain B48-T6. Tautan "cara lain" (kode pemulihan) dirender template.ftl
     induk hanya bila pengguna punya kode pemulihan. -->
<@layout.registrationLayout displayMessage=false; section>
<!-- template: login-rs-wa-otp.ftl (ruang-sehat-pasien) -->
    <#if section = "header">
        ${msg("rsWaJudul")}
    <#elseif section = "form">
        <#assign rsGagalKode = messagesPerField.existsError('otp')>
        <p id="kc-rs-wa-bantuan"><#if rsWaHint??>${msg("rsWaBantuan", rsWaHint)}<#else>${msg("rsWaBantuanTanpaNomor")}</#if></p>
        <form id="kc-rs-wa-otp-form" class="${properties.kcFormClass!}" onsubmit="login.disabled = true; return true;" action="${url.loginAction}" method="post" novalidate="novalidate">
            <div class="${properties.kcFormGroupClass!}">
                <label for="otp" class="${properties.kcLabelClass!}">${msg("rsWaLabelKode")}</label>
                <input id="otp" name="otp" type="text" class="${properties.kcInputClass!}" autocomplete="one-time-code" inputmode="text" maxlength="6" autocapitalize="characters" spellcheck="false" required autofocus<#if rsGagalKode || (message?has_content && message.type == 'error')> aria-describedby="kc-rs-wa-feedback" aria-invalid="${rsGagalKode?c}"</#if>>
            </div>

            <div id="kc-rs-wa-feedback">
                <#if rsGagalKode>
                    <div id="kc-rs-wa-error" class="${properties.kcAlertClass!} pf-m-danger" role="alert">
                        <p class="kc-feedback-text">${kcSanitize(messagesPerField.get('otp'))?no_esc}</p>
                    </div>
                <#elseif message?has_content>
                    <div id="kc-rs-wa-${(message.type == 'error')?then('error', 'notice')}" class="${properties.kcAlertClass!} pf-m-${(message.type == 'error')?then('danger', 'info')}" role="${(message.type == 'error')?then('alert', 'status')}">
                        <p class="kc-feedback-text">${kcSanitize(message.summary)?no_esc}</p>
                    </div>
                </#if>
            </div>

            <div class="${properties.kcFormGroupClass!}">
                <button id="kc-login" name="login" type="submit" class="${properties.kcButtonClass!} ${properties.kcButtonPrimaryClass!} ${properties.kcButtonBlockClass!}">${msg("rsWaTombolMasuk")}</button>
                <button id="kc-rs-wa-resend" name="resend" value="1" type="submit" formnovalidate class="${properties.kcButtonClass!} ${properties.kcButtonSecondaryClass!} ${properties.kcButtonBlockClass!}">${msg("rsWaTombolKirimUlang")}</button>
            </div>
        </form>
        <div id="kc-cs-hint" class="${properties.kcFormGroupClass!}" role="note">
            <p>${msg("rsWaHubungiLayananPelanggan")}</p>
            <p>${msg("rsWaJanganBagikan")}</p>
        </div>
    </#if>
</@layout.registrationLayout>
