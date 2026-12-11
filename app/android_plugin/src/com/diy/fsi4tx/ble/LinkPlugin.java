package com.diy.fsi4tx.ble;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.bluetooth.BluetoothGatt;
import android.bluetooth.BluetoothGattCallback;
import android.bluetooth.BluetoothGattCharacteristic;
import android.bluetooth.BluetoothGattDescriptor;
import android.bluetooth.BluetoothGattService;
import android.bluetooth.BluetoothManager;
import android.bluetooth.BluetoothProfile;
import android.bluetooth.le.BluetoothLeScanner;
import android.bluetooth.le.ScanCallback;
import android.bluetooth.le.ScanResult;
import android.bluetooth.le.ScanSettings;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Base64;
import android.util.Log;

import org.godotengine.godot.Godot;
import org.godotengine.godot.plugin.GodotPlugin;
import org.godotengine.godot.plugin.UsedByGodot;

import java.util.ArrayDeque;
import java.util.Iterator;
import java.util.UUID;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicInteger;

// Minimal BLE link to the FSi4-TX transmitter (Nordic-UART-style service) on the plain Android Bluetooth API.
// Godot drains events with poll(), one "kind|data" per line:
//   status|<text>    human-readable link state
//   up|<mtu>         connected and subscribed, writes are accepted
//   down|<reason>    link lost (reconnect runs automatically while started)
//   rx|<base64>      bytes notified by the transmitter
//   rssi|<dBm>       phone-side signal strength, every 2 s while connected
// Everything is logged under the logcat tag FSI4BLE.
@SuppressLint("MissingPermission")
public class LinkPlugin extends GodotPlugin {
	private static final String TAG = "FSI4BLE";
	private static final UUID SERVICE = UUID.fromString("6e400001-b5a3-f393-e0a9-e50e24dcca9e");
	private static final UUID RX_CHAR = UUID.fromString("6e400002-b5a3-f393-e0a9-e50e24dcca9e"); // app -> tx
	private static final UUID TX_CHAR = UUID.fromString("6e400003-b5a3-f393-e0a9-e50e24dcca9e"); // tx -> app
	private static final UUID CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb");
	private static final int PERM_REQUEST = 4711;
	// Cap on queued events: Godot stops calling poll() in the background while notifications keep arriving (~20 chunks/s)
	private static final int MAX_EVENTS = 256;

	private final ConcurrentLinkedQueue<String> events = new ConcurrentLinkedQueue<>();
	private final AtomicInteger eventCount = new AtomicInteger();
	private final Handler main = new Handler(Looper.getMainLooper());
	private final Object lock = new Object();
	private final ArrayDeque<byte[]> writes = new ArrayDeque<>();

	private String target = "FSi4-TX";
	private boolean wanted = false; // start() called and not stop()ped
	private boolean scanning = false;
	private int scanSeen = 0;
	private boolean permAsked = false;
	private boolean discoveryStarted = false;
	private boolean subscribing = false;
	private BluetoothGatt gatt;
	private BluetoothGattCharacteristic rxChar;
	private boolean up = false;
	private boolean writeBusy = false;
	private byte[] writing; // the chunk in flight, to send again if the write is refused
	private int writeTries = 0;
	private int mtu = 23;


	public LinkPlugin(Godot godot) {
		super(godot);
	}


	@Override
	public String getPluginName() {
		return "FSBLE";
	}


	// Godot API


	// Start (or keep) connecting to the device advertising this name, safe to call repeatedly
	@UsedByGodot
	public void start(String name) {
		main.post(() -> {
			target = name;
			wanted = true;
			if (gatt == null && !scanning) begin();
		});
	}


	@UsedByGodot
	public void stop() {
		main.post(() -> {
			wanted = false;
			stopScan();
			closeGatt("stopped");
		});
	}


	// Queue bytes for the transmitter, split to the negotiated MTU and written one at a time
	@UsedByGodot
	public boolean send(byte[] data) {
		synchronized (lock) {
			if (!up) return false;
			int chunk = Math.max(20, mtu - 3);
			for (int i = 0; i < data.length; i += chunk) {
				int n = Math.min(chunk, data.length - i);
				byte[] part = new byte[n];
				System.arraycopy(data, i, part, 0, n);
				writes.add(part);
			}
		}
		pumpWrites();
		return true;
	}


	// Drain queued events, newline-separated ("" when none)
	@UsedByGodot
	public String poll() {
		StringBuilder sb = new StringBuilder();
		String e;
		while ((e = events.poll()) != null) {
			eventCount.decrementAndGet();
			if (sb.length() > 0) sb.append('\n');
			sb.append(e);
		}
		return sb.toString();
	}


	// Show the permission dialog again (Android may also offer "precise" for location)
	@UsedByGodot
	public void askPermissions() {
		main.post(() -> {
			if (hasPermissions()) {
				begin();
				return;
			}
			Activity a = getActivity();
			if (a != null) a.requestPermissions(requiredPermissions(), PERM_REQUEST);
		});
	}


	// Open this app's page in Android Settings (permissions)
	@UsedByGodot
	public void openSettings() {
		Activity a = getActivity();
		if (a == null) return;
		Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", a.getPackageName(), null));
		i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
		a.startActivity(i);
	}


	// SIM mode: bond with the transmitter so Android's HID host attaches it as a gamepad
	@UsedByGodot
	public String pairGamepad() {
		BluetoothGatt g = gatt;
		if (g == null) return "not connected";
		BluetoothDevice d = g.getDevice();
		if (d.getBondState() == BluetoothDevice.BOND_BONDED) return "already paired";
		if (d.getBondState() == BluetoothDevice.BOND_BONDING) return "pairing...";
		boolean ok = d.createBond();
		Log.i(TAG, "createBond -> " + ok);
		return ok ? "pairing... confirm on the phone" : "pairing could not start";
	}


	// 10 none, 11 bonding, 12 bonded, -1 not connected
	@UsedByGodot
	public int bondState() {
		BluetoothGatt g = gatt;
		return g == null ? -1 : g.getDevice().getBondState();
	}


	// Lifecycle


	@Override
	public void onMainRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
		if (requestCode != PERM_REQUEST) return;
		main.post(() -> {
			if (hasPermissions()) begin();
			else status(missingText());
		});
	}


	@Override
	public void onMainResume() {
		// Returning from Settings: retry if we were waiting for permission or Bluetooth.
		// Never re-open the permission dialog from here, a denial would loop forever.
		main.post(() -> {
			if (!wanted || gatt != null || scanning) return;
			if (hasPermissions()) begin();
			else if (permAsked) status(missingText());
		});
	}


	@Override
	public void onMainDestroy() {
		wanted = false;
		stopScan();
		closeGatt("app closed");
	}


	// Internals (main thread)


	private void event(String kind, String data) {
		events.add(kind + "|" + data);
		if (eventCount.incrementAndGet() > MAX_EVENTS) trimEvents();
	}


	// Nobody is polling: drop the oldest rx / rssi events (stale by now), keep link state events (status / up / down) in order
	private synchronized void trimEvents() {
		int drop = eventCount.get() - MAX_EVENTS / 2;
		if (drop <= 0) return;
		Iterator<String> it = events.iterator();
		while (drop > 0 && it.hasNext()) {
			String e = it.next();
			if (e.startsWith("rx|") || e.startsWith("rssi|")) {
				it.remove();
				eventCount.decrementAndGet();
				drop--;
			}
		}
	}


	private void status(String text) {
		Log.i(TAG, "status: " + text);
		event("status", text);
	}


	private String[] requiredPermissions() {
		if (Build.VERSION.SDK_INT >= 31) {
			// The merged manifest declares BLUETOOTH_SCAN without neverForLocation, so Android silently filters
			// scan results unless location is granted as well
			return new String[]{Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT,
					Manifest.permission.ACCESS_FINE_LOCATION};
		}
		return new String[]{Manifest.permission.ACCESS_FINE_LOCATION};
	}


	private boolean hasPermissions() {
		Context c = getContext();
		for (String p : requiredPermissions()) {
			if (c.checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) return false;
		}
		return true;
	}


	private String missingText() {
		Context c = getContext();
		if (Build.VERSION.SDK_INT >= 31 && (c.checkSelfPermission(Manifest.permission.BLUETOOTH_SCAN) != PackageManager.PERMISSION_GRANTED
				|| c.checkSelfPermission(Manifest.permission.BLUETOOTH_CONNECT) != PackageManager.PERMISSION_GRANTED)) {
			return "permission needed: App info > Permissions > Nearby devices > Allow";
		}
		return "permission needed: App info > Permissions > Location > Allow, with precise location ON";
	}


	private BluetoothAdapter adapter() {
		BluetoothManager m = (BluetoothManager) getContext().getSystemService(Context.BLUETOOTH_SERVICE);
		return m == null ? null : m.getAdapter();
	}


	private void begin() {
		if (!wanted || gatt != null || scanning) return;
		if (!hasPermissions()) {
			if (permAsked) {
				status(missingText());
				return;
			}
			permAsked = true;
			Activity a = getActivity();
			status("asking for Bluetooth permission...");
			if (a != null) a.requestPermissions(requiredPermissions(), PERM_REQUEST);
			return;
		}
		BluetoothAdapter ad = adapter();
		if (ad == null) {
			status("this phone has no Bluetooth");
			return;
		}
		if (!ad.isEnabled()) {
			status("Bluetooth is off - turn it on");
			main.postDelayed(this::begin, 2000);
			return;
		}
		// Already connected at OS level (SIM mode: Android's HID host holds the link after pairing)?
		// The transmitter does not advertise then, so attach to that connection.
		BluetoothDevice known = connectedTarget();
		if (known != null) {
			Log.i(TAG, "using existing connection to " + known.getAddress());
			connect(known);
			return;
		}
		startScan(ad);
	}


	private BluetoothDevice connectedTarget() {
		try {
			BluetoothManager m = (BluetoothManager) getContext().getSystemService(Context.BLUETOOTH_SERVICE);
			if (m == null) return null;
			for (BluetoothDevice d : m.getConnectedDevices(BluetoothProfile.GATT)) {
				if (target.equals(d.getName())) return d;
			}
		} catch (Exception e) {
			Log.w(TAG, "connected devices", e);
		}
		return null;
	}


	// Scanning


	private final ScanCallback scanCb = new ScanCallback() {
		@Override
		public void onScanResult(int callbackType, ScanResult r) {
			if (++scanSeen % 50 == 1) Log.i(TAG, "scan results so far: " + scanSeen);
			String name = r.getScanRecord() != null ? r.getScanRecord().getDeviceName() : null;
			if (name == null) name = r.getDevice().getName();
			if (name == null || !name.equals(target)) return;
			Log.i(TAG, "found " + name + " " + r.getDevice().getAddress() + " rssi " + r.getRssi());
			main.post(() -> {
				if (!scanning) return;
				stopScan();
				connect(r.getDevice());
			});
		}


		@Override
		public void onScanFailed(int errorCode) {
			Log.w(TAG, "scan failed " + errorCode);
			main.post(() -> {
				scanning = false;
				status("scan failed (" + errorCode + "), retrying...");
				main.postDelayed(LinkPlugin.this::begin, 3000);
			});
		}
	};


	private final Runnable scanRestart = () -> {
		// Android quietly throttles very long scans; restart every 25 s (max 5 starts / 30 s)
		if (scanning) {
			stopScan();
			begin();
		}
	};


	private void startScan(BluetoothAdapter ad) {
		BluetoothLeScanner s = ad.getBluetoothLeScanner();
		if (s == null) {
			status("Bluetooth not ready");
			main.postDelayed(this::begin, 2000);
			return;
		}
		ScanSettings settings = new ScanSettings.Builder()
				.setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build();
		try {
			s.startScan(null, settings, scanCb);
			scanning = true;
			status("searching for " + target + "...");
			main.postDelayed(scanRestart, 25000);
		} catch (Exception e) {
			Log.e(TAG, "startScan", e);
			status("scan error: " + e.getMessage());
			main.postDelayed(this::begin, 3000);
		}
	}


	private void stopScan() {
		main.removeCallbacks(scanRestart);
		if (!scanning) return;
		scanning = false;
		try {
			BluetoothAdapter ad = adapter();
			if (ad != null && ad.getBluetoothLeScanner() != null) ad.getBluetoothLeScanner().stopScan(scanCb);
		} catch (Exception e) {
			Log.w(TAG, "stopScan", e);
		}
	}


	// Connecting


	// On a link that already exists (HID) Android reports the MTU twice, discover only once
	private void discoverOnce(BluetoothGatt g) {
		if (discoveryStarted) return;
		discoveryStarted = true;
		if (!g.discoverServices()) fail("service discovery failed to start");
	}


	// Enable notifications. The stack may still be busy with the HID host's requests, so retry
	private void subscribe(BluetoothGatt g, BluetoothGattDescriptor d, int attempt) {
		if (g != gatt) return;
		boolean ok;
		if (Build.VERSION.SDK_INT >= 33) {
			ok = g.writeDescriptor(d, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) == 0;
		} else {
			d.setValue(BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE);
			ok = g.writeDescriptor(d);
		}
		if (ok) return;
		if (attempt < 10) {
			Log.i(TAG, "subscribe busy, retry " + (attempt + 1));
			main.postDelayed(() -> subscribe(g, d, attempt + 1), 200);
		} else {
			fail("could not subscribe to transmitter");
		}
	}


	private void connect(BluetoothDevice d) {
		discoveryStarted = false;
		subscribing = false;
		status("connecting...");
		gatt = d.connectGatt(getContext(), false, gattCb, BluetoothDevice.TRANSPORT_LE);
		if (gatt == null) {
			fail("connect failed");
			return;
		}
		// A connect attempt that never answers: give up after 12 s and scan again
		main.postDelayed(connectTimeout, 12000);
	}


	private final Runnable connectTimeout = () -> {
		if (gatt != null && !up) {
			Log.w(TAG, "connect timeout");
			closeGatt("connect timed out");
			retry();
		}
	};


	private final Runnable rssiPoll = new Runnable() {
		@Override
		public void run() {
			if (gatt != null && up) {
				gatt.readRemoteRssi();
				main.postDelayed(this, 2000);
			}
		}
	};


	private void closeGatt(String reason) {
		main.removeCallbacks(connectTimeout);
		main.removeCallbacks(rssiPoll);
		boolean wasUp;
		synchronized (lock) {
			wasUp = up;
			up = false;
			mtu = 23; // per connection: a failed MTU exchange must not reuse the last link's value
			writes.clear();
			writeBusy = false;
			writeTries = 0;
			rxChar = null;
		}
		if (gatt != null) {
			try {
				gatt.disconnect();
				gatt.close();
			} catch (Exception e) {
				Log.w(TAG, "close", e);
			}
			gatt = null;
		}
		if (wasUp) event("down", reason);
	}


	private void retry() {
		if (wanted) main.postDelayed(this::begin, 1500);
	}


	private void fail(String why) {
		Log.w(TAG, why);
		status(why);
		closeGatt(why);
		retry();
	}


	// GATT callbacks (binder thread)


	private final BluetoothGattCallback gattCb = new BluetoothGattCallback() {
		@Override
		public void onConnectionStateChange(BluetoothGatt g, int st, int newState) {
			Log.i(TAG, "connection state " + newState + " status " + st);
			main.post(() -> {
				if (g != gatt) return;
				if (newState == BluetoothProfile.STATE_CONNECTED && st == BluetoothGatt.GATT_SUCCESS) {
					status("connected, setting up...");
					g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH);
					if (!g.requestMtu(247)) discoverOnce(g);
				} else {
					fail(st == 0 ? "disconnected" : "link lost (status " + st + ")");
				}
			});
		}


		@Override
		public void onMtuChanged(BluetoothGatt g, int newMtu, int st) {
			Log.i(TAG, "mtu " + newMtu + " status " + st);
			synchronized (lock) {
				if (st == BluetoothGatt.GATT_SUCCESS) mtu = newMtu;
			}
			main.post(() -> {
				if (g == gatt) discoverOnce(g);
			});
		}


		@Override
		public void onServicesDiscovered(BluetoothGatt g, int st) {
			main.post(() -> {
				if (g != gatt) return;
				BluetoothGattService s = g.getService(SERVICE);
				if (st != BluetoothGatt.GATT_SUCCESS || s == null) {
					fail("transmitter app service not found (status " + st + ")");
					return;
				}
				BluetoothGattCharacteristic tx = s.getCharacteristic(TX_CHAR);
				BluetoothGattCharacteristic rx = s.getCharacteristic(RX_CHAR);
				if (tx == null || rx == null) {
					fail("transmitter characteristics missing");
					return;
				}
				synchronized (lock) {
					rxChar = rx;
				}
				g.setCharacteristicNotification(tx, true);
				BluetoothGattDescriptor d = tx.getDescriptor(CCCD);
				if (d == null) {
					ready();
					return;
				}
				if (subscribing) return; // a second discovery result on the same link
				subscribing = true;
				subscribe(g, d, 0);
			});
		}


		@Override
		public void onDescriptorWrite(BluetoothGatt g, BluetoothGattDescriptor d, int st) {
			Log.i(TAG, "cccd write status " + st);
			main.post(() -> {
				if (g != gatt) return;
				if (st == BluetoothGatt.GATT_SUCCESS) ready();
				else fail("subscribe failed (status " + st + ")");
			});
		}


		// API 33+
		@Override
		public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c, byte[] value) {
			if (TX_CHAR.equals(c.getUuid())) event("rx", Base64.encodeToString(value, Base64.NO_WRAP));
		}


		// API < 33
		@Override
		@SuppressWarnings("deprecation")
		public void onCharacteristicChanged(BluetoothGatt g, BluetoothGattCharacteristic c) {
			if (Build.VERSION.SDK_INT < 33 && TX_CHAR.equals(c.getUuid())) {
				event("rx", Base64.encodeToString(c.getValue(), Base64.NO_WRAP));
			}
		}


		@Override
		public void onCharacteristicWrite(BluetoothGatt g, BluetoothGattCharacteristic c, int st) {
			boolean ok = st == BluetoothGatt.GATT_SUCCESS;
			if (!ok) Log.w(TAG, "write status " + st + ", try " + (writeTries + 1));
			synchronized (lock) {
				boolean live = up && g == gatt;
				if (ok) {
					writeTries = 0;
				} else if (live && writing != null && ++writeTries <= 3) {
					writes.addFirst(writing);
				} else if (live) {
					// Gave up: drop the queue and end the broken line, so the next command isn't glued to it
					writes.clear();
					writes.add(new byte[] {'\n'});
					writeTries = 0;
				}
				writeBusy = false;
			}
			if (ok) pumpWrites();
			else main.postDelayed(LinkPlugin.this::pumpWrites, 50);
		}


		@Override
		public void onReadRemoteRssi(BluetoothGatt g, int rssi, int st) {
			if (st == BluetoothGatt.GATT_SUCCESS) event("rssi", Integer.toString(rssi));
		}
	};


	private void ready() {
		main.removeCallbacks(connectTimeout);
		int m;
		synchronized (lock) {
			up = true;
			m = mtu;
		}
		Log.i(TAG, "link up, mtu " + m);
		status("connected");
		event("up", Integer.toString(m));
		main.postDelayed(rssiPoll, 1000);
	}


	@SuppressWarnings("deprecation")
	private void pumpWrites() {
		BluetoothGatt g;
		BluetoothGattCharacteristic c;
		byte[] data;
		synchronized (lock) {
			if (!up || writeBusy || writes.isEmpty() || rxChar == null || gatt == null) return;
			data = writes.poll();
			writing = data;
			g = gatt;
			c = rxChar;
			writeBusy = true;
		}
		boolean ok;
		try {
			if (Build.VERSION.SDK_INT >= 33) {
				ok = g.writeCharacteristic(c, data, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == 0;
			} else {
				c.setWriteType(BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT);
				c.setValue(data);
				ok = g.writeCharacteristic(c);
			}
		} catch (Exception e) {
			Log.w(TAG, "write", e);
			ok = false;
		}
		if (ok) return;
		// Stack busy (e.g. an RSSI read in flight): put it back and try again shortly.
		// Not once the link went down meanwhile: closeGatt() emptied the queue, and a leftover chunk
		// would be sent in front of the next connection's first message.
		boolean again;
		synchronized (lock) {
			again = up && g == gatt;
			if (again) writes.addFirst(data);
			writeBusy = false;
		}
		if (again) main.postDelayed(this::pumpWrites, 20);
	}
}
