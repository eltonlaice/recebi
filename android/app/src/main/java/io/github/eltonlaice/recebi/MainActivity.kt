package io.github.eltonlaice.recebi

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.telephony.SubscriptionManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.util.Date
import java.util.Locale

// UI text is Portuguese: the users are Mozambican merchants.

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        SyncWorker.schedulePeriodic(this)
        setContent { MaterialTheme { Surface(Modifier.fillMaxSize().safeDrawingPadding()) { App() } } }
    }
}

private val permissions = arrayOf(Manifest.permission.RECEIVE_SMS, Manifest.permission.READ_SMS, Manifest.permission.READ_PHONE_STATE)

@Composable
private fun App() {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val cfg = remember { Config(ctx) }
    var setup by remember { mutableStateOf(!cfg.paired || cfg.simNumbers.isEmpty()) }
    if (setup) SetupScreen(cfg) { setup = false } else PaymentsScreen(cfg) { setup = true }
}

@SuppressLint("MissingPermission") // only called after READ_PHONE_STATE is granted
@Composable
private fun SetupScreen(cfg: Config, done: () -> Unit) {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    fun granted() = permissions.all { ctx.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }
    var hasPermissions by remember { mutableStateOf(granted()) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { hasPermissions = granted() }

    var url by remember { mutableStateOf(cfg.serverUrl) }
    var deviceId by remember { mutableStateOf(cfg.deviceId) }
    var secret by remember { mutableStateOf(cfg.secret) }
    val sims = if (hasPermissions) ctx.getSystemService(SubscriptionManager::class.java).activeSubscriptionInfoList.orEmpty() else emptyList()
    var numbers by remember { mutableStateOf(cfg.simNumbers) }

    Column(Modifier.padding(16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Configuração", style = MaterialTheme.typography.headlineSmall)

        if (!hasPermissions) {
            Text("O Recebi precisa de ler os SMS de pagamento e de saber que SIMs tem o telemóvel.")
            Button(onClick = { ask.launch(permissions) }) { Text("Dar permissões") }
            return@Column
        }

        Text("Número de carteira de cada SIM", fontWeight = FontWeight.Bold)
        sims.forEach { sim ->
            OutlinedTextField(
                value = numbers[sim.subscriptionId].orEmpty(),
                onValueChange = { numbers = numbers + (sim.subscriptionId to it) },
                label = { Text("SIM ${sim.simSlotIndex + 1} · ${sim.carrierName}") },
                singleLine = true, modifier = Modifier.fillMaxWidth(),
            )
        }

        Text("Servidor (opcional: sem servidor a app funciona só no balcão)", fontWeight = FontWeight.Bold)
        OutlinedTextField(url, { url = it }, label = { Text("Endereço, ex.: https://pagamentos.minhaloja.co.mz") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(deviceId, { deviceId = it }, label = { Text("ID do dispositivo") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(secret, { secret = it }, label = { Text("Segredo") }, singleLine = true, modifier = Modifier.fillMaxWidth())

        val power = ctx.getSystemService(PowerManager::class.java)
        if (!power.isIgnoringBatteryOptimizations(ctx.packageName)) {
            Text("Para não perder SMS, o Android não deve fechar o Recebi em segundo plano.")
            OutlinedButton(onClick = {
                ctx.startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${ctx.packageName}")))
            }) { Text("Desativar otimização de bateria") }
        }

        Button(enabled = numbers.values.any(String::isNotBlank), onClick = {
            cfg.serverUrl = url; cfg.deviceId = deviceId; cfg.secret = secret; cfg.simNumbers = numbers
            Db.get(ctx).fillAccounts(cfg.simNumbers)
            SyncWorker.enqueue(ctx)
            done()
        }) { Text("Guardar") }
    }
}

@Composable
private fun PaymentsScreen(cfg: Config, openSetup: () -> Unit) {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val db = remember { Db.get(ctx) }
    var query by remember { mutableStateOf("") }
    var rows by remember { mutableStateOf(emptyList<Sms>()) }
    var status by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf<Sms?>(null) }

    suspend fun reload() = withContext(Dispatchers.IO) {
        rows = db.search(query)
        val parts = listOfNotNull(
            "Por enviar: ${db.count(SyncState.PENDING)}".takeIf { cfg.paired },
            db.count(SyncState.UNRECOGNIZED).takeIf { it > 0 }?.let { "Não reconhecidos: $it" },
            cfg.lastSync.takeIf { it > 0 }?.let { "Último envio: ${time(it)}" },
            cfg.lastError?.let { "Erro: $it" },
        )
        status = parts.joinToString(" · ")
    }

    // Catch up on SMS received while the app was closed, then refresh every few seconds.
    // ponytail: polling the local DB is enough for a counter screen; switch to a Flow if it ever matters.
    LaunchedEffect(query) {
        withContext(Dispatchers.IO) { runCatching { SmsIntake.scanInbox(ctx) } }
        while (true) { reload(); delay(3000) }
    }

    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text("Pagamentos", style = MaterialTheme.typography.headlineSmall)
            TextButton(onClick = openSetup) { Text("Configuração") }
        }
        if (status.isNotEmpty()) Text(status, style = MaterialTheme.typography.bodySmall)
        OutlinedTextField(query, { query = it }, label = { Text("Procurar número, nome, valor ou ID") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        LazyColumn {
            items(rows, key = { it.id }) { s -> PaymentRow(s) { selected = s }; HorizontalDivider() }
        }
    }

    selected?.let { s -> UseDialog(s, onDismiss = { selected = null }) { note -> db.markUsed(s.id, note); SyncWorker.enqueue(ctx); selected = null } }
}

@Composable
private fun PaymentRow(s: Sms, onClick: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 10.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(s.amount?.let(::money) ?: "Não reconhecido", fontWeight = FontWeight.Bold)
            Text(time(s.smsTime), style = MaterialTheme.typography.bodySmall)
        }
        Text(listOfNotNull(s.payerName, s.payerNumber, Provider.label(s.provider)).joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
        when {
            s.usedAt != null -> Text("USADO" + (s.note?.let { " · $it" } ?: ""), color = Color(0xFF8A5A00), style = MaterialTheme.typography.bodySmall)
            s.txId == null -> Text(s.body, style = MaterialTheme.typography.bodySmall, maxLines = 3)
            else -> Text("ID ${s.txId}", style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun UseDialog(s: Sms, onDismiss: () -> Unit, onUse: (String) -> Unit) {
    var note by remember { mutableStateOf(s.note.orEmpty()) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(s.amount?.let(::money) ?: "SMS") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(s.body, style = MaterialTheme.typography.bodySmall)
                if (s.usedAt != null) Text("Já marcado como usado às ${time(s.usedAt)}.", fontWeight = FontWeight.Bold)
                else OutlinedTextField(note, { note = it }, label = { Text("Nota (ex.: pão + refresco)") })
            }
        },
        confirmButton = { if (s.usedAt == null && s.txId != null) Button(onClick = { onUse(note) }) { Text("Marcar como usado") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Fechar") } },
    )
}

private val mz = Locale("pt", "MZ")
// Same style as the portal: 1.200,00 MT (the pt-MZ locale would group with spaces).
internal fun money(cents: Long) =
    String.format(Locale.US, "%,.2f", cents / 100.0).replace(',', '_').replace('.', ',').replace('_', '.') + " MT"
private fun time(ms: Long): String = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT, mz).format(Date(ms))
