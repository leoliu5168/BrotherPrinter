package tw.swiftprint.device

import android.print.PrintAttributes
import android.print.PrintAttributes.MediaSize
import android.print.PrintAttributes.Resolution
import android.print.PrinterCapabilitiesInfo
import android.print.PrinterId
import android.print.PrinterInfo
import android.printservice.PrintService
import android.printservice.PrinterDiscoverySession
import org.json.JSONObject

/** The list of printers in Android's print dialog, for as long as that is open. */
internal class Printers(private val service: PrintService) : PrinterDiscoverySession() {
    /**
     * The printer chosen in the app is there at once, ready to be used, and the search for others
     * starts behind it. It is never shown as unavailable: Android then refuses to print on it, while
     * all it takes may be to wake it up, which happens when the job comes.
     */
    override fun onStartPrinterDiscovery(first: List<PrinterId>) {
        current = this
        showSaved()
        Phone.hearMulticast(on = true, SEARCH)
        core.ask("discover", JSONObject().put("on", true))
    }

    override fun onStopPrinterDiscovery() {
        core.ask("discover", JSONObject().put("on", false))
        Phone.hearMulticast(on = false, SEARCH)
    }

    /** Printers that Android remembers. One we do not know yet may turn up in the search. */
    override fun onValidatePrinters(printers: List<PrinterId>) = showSaved()

    /** The user has selected this one: say how it is. The answer comes through [show]. */
    override fun onStartPrinterStateTracking(printer: PrinterId) {
        core.ask("look", JSONObject().put("id", printer.localId))
    }

    override fun onStopPrinterStateTracking(printer: PrinterId) {}

    override fun onDestroy() {
        if (current === this) current = null
    }

    private fun showSaved() {
        core.ask("saved").optJSONObject("printer")?.let(::show)
    }

    private fun show(printer: JSONObject) {
        // Stays the same when the printer gets another address and when the phone is restarted.
        val id = service.generatePrinterId(printer.getString("id"))
        val info = PrinterInfo.Builder(id, printer.getString("name"), PrinterInfo.STATUS_IDLE)
            .setDescription(printer.getString("description"))
            .setCapabilities(abilities(id))
            .build()
        addPrinters(listOf(info))
    }

    companion object {
        private const val SEARCH = "search"
        private val core get() = SwiftPrintService.core
        private var current: Printers? = null

        /** Found, or something new about it. */
        fun found(printer: JSONObject) {
            current?.takeUnless { it.isDestroyed }?.show(printer)
        }

        private fun abilities(id: PrinterId) = PrinterCapabilitiesInfo.Builder(id)
            .addMediaSize(MediaSize.ISO_A4, true)
            .addMediaSize(MediaSize.ISO_A5, false)
            .addMediaSize(MediaSize.ISO_A6, false)
            .addMediaSize(MediaSize.JIS_B5, false)
            .addMediaSize(MediaSize.NA_LETTER, false)
            .addMediaSize(MediaSize.NA_LEGAL, false)
            .addResolution(Resolution("normal", "600 dpi", 600, 600), true)
            .addResolution(Resolution("fine", "1200 dpi", FINE, FINE), false)
            .setColorModes(PrintAttributes.COLOR_MODE_MONOCHROME, PrintAttributes.COLOR_MODE_MONOCHROME)
            .setDuplexModes(PrintAttributes.DUPLEX_MODE_NONE, PrintAttributes.DUPLEX_MODE_NONE)
            // MARGINS in crates/bp-print/src/document.rs, 8 and 16 points, in thousandths of an inch.
            .setMinMargins(PrintAttributes.Margins(112, 223, 112, 112))
            .build()

        const val FINE = 1200

        /** `PaperSize` in bp-types. */
        fun paper(size: MediaSize?): String = when (size?.asPortrait()) {
            MediaSize.ISO_A5 -> "a5"
            MediaSize.ISO_A6 -> "a6"
            MediaSize.JIS_B5 -> "b5"
            MediaSize.NA_LETTER -> "letter"
            MediaSize.NA_LEGAL -> "legal"
            else -> "a4"
        }
    }
}
