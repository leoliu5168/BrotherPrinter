package tw.swiftprint.tester;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;

/** The documents in assets/docs. index.tsv there has a line for each: file, name to show, type. */
public class Docs extends ContentProvider {
    static Uri uri(String file) {
        return new Uri.Builder().scheme("content").authority("tw.swiftprint.tester.docs").appendPath(file).build();
    }

    /** File, name to show, type. */
    static String[] entry(Context context, String file) {
        try (BufferedReader lines = new BufferedReader(
                new InputStreamReader(context.getAssets().open("docs/index.tsv"), StandardCharsets.UTF_8))) {
            for (String line; (line = lines.readLine()) != null; ) {
                String[] entry = line.split("\t");
                if (entry[0].equals(file)) return entry;
            }
        } catch (IOException e) {
            throw new IllegalStateException(e);
        }
        throw new IllegalArgumentException("no document " + file);
    }

    static File copy(Context context, String file) throws IOException {
        File copy = new File(context.getCacheDir(), file);
        try (InputStream from = context.getAssets().open("docs/" + file); OutputStream to = new FileOutputStream(copy)) {
            pump(from, to);
        }
        return copy;
    }

    static void pump(InputStream from, OutputStream to) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        for (int n; (n = from.read(buffer)) > 0; ) to.write(buffer, 0, n);
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        try {
            return ParcelFileDescriptor.open(copy(getContext(), uri.getLastPathSegment()), ParcelFileDescriptor.MODE_READ_ONLY);
        } catch (IOException e) {
            throw new FileNotFoundException(e.toString());
        }
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] args, String order) {
        String[] columns = projection != null ? projection : new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        Object[] row = new Object[columns.length];
        for (int i = 0; i < columns.length; i++) {
            if (OpenableColumns.DISPLAY_NAME.equals(columns[i])) row[i] = entry(getContext(), uri.getLastPathSegment())[1];
        }
        MatrixCursor cursor = new MatrixCursor(columns);
        cursor.addRow(row);
        return cursor;
    }

    @Override
    public String getType(Uri uri) {
        return entry(getContext(), uri.getLastPathSegment())[2];
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] args) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] args) {
        return 0;
    }
}
