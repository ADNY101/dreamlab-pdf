# DreamLab PDF · 1.0 Release Candidate 2

## Windows setup

Run **DreamLab-PDF-1.0-RC2.msi** for a per-user installation with a Start menu shortcut. The installer leaves the default PDF app unchanged. To add the optional **Open with** entry at first installation, run this command from the download folder.

```powershell
msiexec.exe /i "DreamLab-PDF-1.0-RC2.msi" INSTALLLEVEL=2
```

Remove the installed app through **Settings → Apps → Installed apps**. Saved profiles, layouts and version history remain in your Windows account. The portable ZIP runs without installation. Extract the folder first. Both builds are unsigned release candidates. The ZIP includes two scan examples and **Rebuilt-Columns.pdf**, a searchable example you can open with **DreamFlow → Resume document**.

## Interface languages

This build adds 3,265 translations across Arabic, Brazilian Portuguese, Bulgarian, French, German, Hungarian, Italian, Japanese, Russian, Simplified Chinese and Ukrainian. The Windows app uses locally installed fonts for additional scripts when available. If characters appear as empty squares, check the corresponding Windows language fonts. These are separate from the recognition language pack for scanned pages. DreamCommand still expects instructions in English.

## Start working

Open **DreamLab-PDF.exe** and choose **DreamLab Studio** on the toolbar or under **Menu**. The nine tools share a resizable panel. The source PDF stays visible beside it. Work is local, including OCR, font matching and Windows speech.

## Review a form before saving

Open **Autopilot** and look under **DreamVerify**. Use **First** and **Compare** to review inconsistent email or phone answers in related fields. **Check text fit** jumps to possible clipping. **Check request** points to an attachment instruction when the PDF has no embedded file. You decide which values to change.

These checks are advisory. Text fit depends on the actual font and viewer. Attachment checks look for English instructions in selectable text and field labels. They cannot read image-only requests or confirm that a separately sent or embedded document is the right one.

## Pair your phone

1. Put your phone and PC on the same trusted private Wi-Fi network or personal hotspot. Internet access is unnecessary. Transfers use **HTTPS with TLS 1.3**. DreamLab creates a fresh self-signed certificate each time. Your browser may warn or block the connection. Before opening the page, compare the SHA-256 certificate fingerprint on the phone with the one on your PC. If you cannot verify it or the values differ, stop pairing and use USB import.
2. Open **DreamCapture → Pair phone** and scan the QR code with your phone camera. Alternatively, type the displayed HTTPS address in the phone browser and enter the eight-digit code. Leave DreamCapture open.
3. Choose a photo, take a new one or draw a signature. Review it on the phone and tap **Send to computer**. Only the chosen item transfers. DreamLab never serves your open PDFs to the phone.
4. Check the preview on the PC. **Open photo as PDF** makes a new document. **Review signature** opens the signature dialog, where **Apply** saves the signature for reuse. Open a PDF before importing a signature.

**New code** discards a pending pairing. Check the countdown on both devices, use **Undo stroke** when signing, and wait for the transfer confirmation. Each connection closes after one upload, three minutes or five incorrect codes. **Stop pairing** cancels it. Switching away from DreamCapture discards a pending transfer. If the phone cannot connect, try **Refresh networks**, select the PC's private IPv4 address on the same network, and start again. Guest networks may block connections between devices. A Windows firewall restriction can also block incoming connections. Local import and clipboard remain available.

## Keep versions on this computer

In **DreamTime**, choose **Capture snapshot** to keep a named version under your Windows account. Enable **Keep a version on each save in this tab** to add a checkpoint after successful saves. This setting is per tab. **Keep manual snapshots in memory only** excludes manual checkpoints from disk.

Reopen the file and choose **Compare page** or **Open snapshot copy**. If a file has moved, check **Other documents and unsaved copies**, or open DreamTime from Home. Versions contain the full PDF, including earlier content you may have removed. They are encrypted using Windows user protection and stored under `%LOCALAPPDATA%\DreamLab PDF\DreamTime-v1`. They are local to your Windows account. Search by name or date (YYYY-MM-DD) and select **Oldest first** to reverse the order. The library supports up to 256 checkpoints, 2 GiB total and 256 MiB per PDF. Older checkpoints still open. DreamTime loads new checkpoint PDFs on demand. Discard unwanted versions explicitly to free space.

## Arrange pages on the infinite canvas

Choose **DreamSpace → Open infinite canvas**. Pick an open PDF and **Place page**. Drag the background to pan, scroll to zoom around the pointer, and double-click a card to focus. **Fit all** returns to the overview. **Tidy grid** straightens the layout.

The number on each card controls the assembled PDF. Move cards freely while comparing content. Choose **Order by rows** when you want their positions to determine the reading order, then **Assemble numbered pages**. Save the new tab. Under **Saved layouts**, enter a name and choose **Save layout**. Choose **Replace layout** to update an existing layout. Changes since your last save are temporary. **Load layout** restores the page order, positions, pan and zoom using full encrypted PDF copies, even if the originals moved. These may contain sensitive pages you did not place. Delete unneeded layouts using **Delete layout**. Your Windows account can keep 64 layouts under %LOCALAPPDATA%\DreamLab PDF\DreamSpace-v1, each with up to 128 MiB of unique source PDFs. The canvas supports 2–500% zoom and up to 250 distinct source pages.

## Give DreamCommand a sequence

Try these instructions on a multipage PDF. **Preview steps** shows the resulting order before **Run steps**. A single undo reverses the sequence.

- “Move the last two pages to the front then rotate them left.”
- “Duplicate pages 1 and 2 then rotate the copies left.”
- “Insert two blank pages after this page then swap pages one and three.”
- “Rotate all pages except the first upside down.”

DreamCommand understands supported English page operations. It runs locally and requires no model download. Use the dedicated tools for deletion, saving or sending.

## Try DreamFlow

1. Open **Complex-Rot90.pdf** and choose **DreamFlow**. The sample uses a rotated page, a gradient heading and a thin blue line. If a scan opens sideways, choose **Turn left** or **Turn right** to correct the page and repeat OCR.
2. Click **Quarterly report** on the page. Select the text and type **April report**. Check the suggested font and size. Press **Enter** to apply, or use **Cancel** to discard the draft.
3. Inspect the background and nearby graphics. Undo if the result looks wrong. Use **Save as…** to keep the original, then reopen your copy. The other sample, **Complex-OCR.pdf**, includes a hidden text layer.

Direct replacement edits the original image at source resolution and adds searchable text. It samples nearby paper to repair letter strokes and tries to preserve crossing rules. Matching hidden OCR runs are removed. **Create form fields** keeps the source image underneath an interactive field.

## Rebuild a complex scan

1. Choose **DreamFlow → Rebuild document**. Leave **Keep source positions** enabled for forms, mixed page sizes and columns. DreamFlow uses a losslessly compressed rendering of each page with searchable text aligned to the scan. The original file stays separate.
2. Choose **Reading order** above the preview. Click a numbered region and use **Earlier** or **Later** to correct the sequence within that page. This changes the PDF text order while keeping the page artwork in place. Some PDF readers impose their own order when copying columns.
3. Turn off **Reading order** to type on a recognized region. Review corrected text and checkboxes. DreamFlow repairs the image under edited regions and fits replacement text into the space. Nearby lines or patterned paper may need a closer look.
4. Choose **Create editable PDF** and **Save as**. To edit the saved copy again, choose **Resume document**. Retain the original for high-resolution work and verification.

Clear **Keep source positions** for long replacements and continuous reflow. Structural changes such as adding blocks, changing columns or rearranging table rows can switch to flow automatically. Flow uses the first page size throughout and recreates artwork and spacing. Undo structural changes before export to return to the scan. A copy saved in continuous flow does not include the original page backings.

For a large scan image covering at least 40% of a page, DreamFlow samples the page at the image density up to 8,192 pixels per side and about 32 megapixels. Other pages use up to 1,728 pixels on the long side and 3 pixels per PDF point. Very large edits above 4 megapixels need a smaller region or continuous flow. Sparse or small text can trigger a second local OCR pass at higher resolution. Rebuild up to 120 pages at once. Large documents may reach the limits of 128 MiB of compressed scans, 32 MiB of extracted artwork or 1,800 blocks sooner. Local OCR can miss faint, handwritten or overlapping text. If no words are recognized on a page, inspect it manually. Check names, totals and small labels before sharing. Rebuilding does not preserve live form behavior, links or digital signatures. The copy includes editable layout metadata. Use dedicated redaction tools for confidential removals.

Quarter-turn page and image rotations are supported. Direct replacement requires an unsigned document and a supported opaque image up to 32 megapixels. Fully overlapping text, ambiguous image layers and partial edits to an earlier paragraph or grid may be refused. Select the entire region or use a separate copy. Photos, mottled paper, low contrast, skew and decorative text can still need manual review. Table restructuring redraws the selected grid. For sensitive material use **Redact** and verify the output.

DreamFlow embeds compatible static TrueType fonts that permit editable embedding. Scan matches are estimates. Editing uses the Western European PDF character set. Full font files can increase file size.

## Intelligence

| Tool | Try it |
| --- | --- |
| DreamLens | Select text in a PDF or paste two amounts such as $45.25 and $29.00. Review the values behind the total. Try a date such as 2027-01-18 and add seven days. Multiline text can be copied as spreadsheet columns. |
| DreamMirror | Open two forms with matching text fields. Return to the source, choose **Find matches**, then check each destination you approve. Review each edited tab and save separately. **Undo last sync** skips destinations changed since the sync. |
| DreamCommand | Preview up to 12 page operations. Move, swap, reverse, reorder, rotate, duplicate or insert blank pages. |

## Document protection

| Tool | Try it |
| --- | --- |
| DreamGuard | Choose **Inspect document**, then **Create sharing copy**. Check the second report and open the reviewed copy. Fields may be flattened. Check visible answers, images and remaining private information yourself. |
| DreamTime | Compare a saved version with the open document, restore an individual changed text field or open the earlier PDF separately. |
| DreamErase | Adjust shadow removal, deskew or grayscale. Choose **Preview cleanup** and review both images. **Open cleaned page** creates one flattened image page. Keep the source for selectable text, forms and annotations. |

## Workspace

| Tool | Try it |
| --- | --- |
| DreamRead | Adjust text size and line spacing. Choose **Read aloud** with an installed Windows voice. Pages without text use local Windows OCR. The reader handles one page at a time, up to 100 KB of text. |
| DreamCapture | Pair a phone or import from disk, USB or clipboard. Use **Straighten a copy** for a separate flattened page. **Manual corners** acts on the current document. |
| DreamSpace | Assemble pages from open PDFs in the list or on the canvas. If you edit a source, add its pages again. |

Some actions are disabled on protected or signed files. Save any new tabs you want to keep before closing DreamLab.
