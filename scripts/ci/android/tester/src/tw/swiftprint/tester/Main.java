package tw.swiftprint.tester;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import android.print.PageRange;
import android.print.PrintAttributes;
import android.print.PrintDocumentAdapter;
import android.print.PrintDocumentInfo;
import android.print.PrintJob;
import android.print.PrintManager;
import android.util.Log;
import android.view.Gravity;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.ArrayList;

/**
 * Does what the extra "do" says with the documents in "docs" (names separated by commas):
 * send, view: hand them to another app, "to" names its package, otherwise Android asks.
 * print: Android's print dialog with a PDF that is there already, as a PDF viewer does it.
 * web: the same with a web page, which is laid out for the paper that the user picks.
 * jobs: write the state of this app's print jobs to the log.
 */
public class Main extends Activity {
    private static final String TAG = "Tester";
    /** Android prints a web page only as long as somebody holds on to it. */
    private WebView page;
    private TextView text;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        text = new TextView(this);
        text.setText("Tester");
        text.setGravity(Gravity.CENTER);
        setContentView(text);
        if (state == null) act(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        act(intent);
    }

    private void act(Intent intent) {
        String what = intent.getStringExtra("do");
        if (what == null) return;
        String[] docs = intent.getStringExtra("docs") == null ? new String[0] : intent.getStringExtra("docs").split(",");
        switch (what) {
            case "send":
            case "view":
                hand(what.equals("view"), docs, intent.getStringExtra("to"));
                break;
            case "print":
                printers().print(Docs.entry(this, docs[0])[1], new Pdf(docs[0], intent.getIntExtra("pages", 1)), null);
                break;
            case "web":
                printPage(docs[0]);
                break;
            case "jobs":
                for (PrintJob job : printers().getPrintJobs()) Log.i(TAG, "job " + job.getInfo());
                Log.i(TAG, "jobs end");
                break;
            default:
                throw new IllegalArgumentException(what);
        }
    }

    private PrintManager printers() {
        return getSystemService(PrintManager.class);
    }

    private void hand(boolean view, String[] docs, String to) {
        ArrayList<Uri> uris = new ArrayList<>();
        for (String doc : docs) uris.add(Docs.uri(doc));
        String type = getContentResolver().getType(uris.get(0));
        Intent intent;
        if (view) {
            intent = new Intent(Intent.ACTION_VIEW).setDataAndType(uris.get(0), type);
        } else if (docs.length == 1) {
            intent = new Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uris.get(0));
        } else {
            intent = new Intent(Intent.ACTION_SEND_MULTIPLE).setType("*/*").putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris);
        }
        ClipData clip = ClipData.newRawUri(null, uris.get(0));
        for (Uri uri : uris.subList(1, uris.size())) clip.addItem(new ClipData.Item(uri));
        intent.setClipData(clip);
        // A task of its own, as file managers do it.
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
        if (to != null) startActivity(intent.setPackage(to));
        else if (view) startActivity(intent);
        else startActivity(Intent.createChooser(intent, null));
    }

    private void printPage(String doc) {
        page = new WebView(this);
        page.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                String name = Docs.entry(Main.this, doc)[1];
                printers().print(name, view.createPrintDocumentAdapter(name), new PrintAttributes.Builder().build());
            }
        });
        page.loadUrl("file:///android_asset/docs/" + doc);
    }

    private final class Pdf extends PrintDocumentAdapter {
        private final String doc;
        private final int pages;

        Pdf(String doc, int pages) {
            this.doc = doc;
            this.pages = pages;
        }

        @Override
        public void onLayout(PrintAttributes before, PrintAttributes now, CancellationSignal cancel, LayoutResultCallback done, Bundle extras) {
            PrintDocumentInfo info = new PrintDocumentInfo.Builder(doc)
                .setContentType(PrintDocumentInfo.CONTENT_TYPE_DOCUMENT)
                .setPageCount(pages)
                .build();
            done.onLayoutFinished(info, before == null);
        }

        @Override
        public void onWrite(PageRange[] wanted, ParcelFileDescriptor to, CancellationSignal cancel, WriteResultCallback done) {
            try (FileInputStream from = new FileInputStream(Docs.copy(Main.this, doc));
                 FileOutputStream out = new FileOutputStream(to.getFileDescriptor())) {
                Docs.pump(from, out);
                done.onWriteFinished(new PageRange[] {PageRange.ALL_PAGES});
            } catch (IOException e) {
                done.onWriteFailed(e.toString());
            }
        }
    }
}
