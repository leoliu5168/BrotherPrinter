package tw.swiftprint.device

import android.printservice.PrintJob
import android.printservice.PrintService
import android.printservice.PrinterDiscoverySession
import org.json.JSONObject

/**
 * "列印" in any other app: that app lays out its pages, Android makes them a PDF, and we print it
 * as it is. Android binds this service, with or without the app being open, while its print dialog
 * is on the screen and until the last job has ended.
 *
 * The class name is part of what Android remembers about a printer the user has chosen. With
 * another name they would have to choose it again.
 */
class SwiftPrintService : PrintService() {
    override fun onConnected() {
        core.ask("connected", JSONObject().put("on", true))
        SystemJobs.start()
    }

    override fun onDisconnected() {
        core.ask("connected", JSONObject().put("on", false))
    }

    override fun onCreatePrinterDiscoverySession(): PrinterDiscoverySession = Printers(this)

    override fun onPrintJobQueued(job: PrintJob) = SystemJobs.print(job)

    override fun onRequestCancelPrintJob(job: PrintJob) = SystemJobs.cancel(job)

    internal companion object {
        /** Replaced in tests, which have no Rust. */
        var replacement: Core? = null
        val core: Core get() = replacement ?: Native
    }
}
