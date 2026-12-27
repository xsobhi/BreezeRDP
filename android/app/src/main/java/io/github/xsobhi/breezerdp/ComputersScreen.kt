package io.github.xsobhi.breezerdp

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsTopHeight
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** Search helps only where looking no longer does. */
const val MANY = 8

@Composable
fun ComputersScreen(
    list: List<Computer>, connect: (Computer) -> Unit, edit: (Computer) -> Unit, delete: (Computer) -> Unit, restore: (Computer) -> Unit,
) = Box(Modifier.fillMaxSize()) {
    val notes = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    fun remove(computer: Computer) {
        delete(computer)
        scope.launch {
            notes.currentSnackbarData?.dismiss()
            val pressed = notes.showSnackbar(
                context.getString(R.string.deleted, computer.title), context.getString(R.string.undo), duration = SnackbarDuration.Long,
            )
            if (pressed == SnackbarResult.ActionPerformed) restore(computer)
        }
    }
    val copy: (Computer) -> Unit = {
        // A kept password stays with the one it was typed for.
        edit(it.copy(id = Computer().id, name = context.getString(R.string.copy_of, it.title), used = 0, sealed = ""))
    }
    if (list.isEmpty()) Empty { edit(Computer()) }
    else {
        Filled(list, Actions(connect, edit, copy, ::remove))
        ExtendedFloatingActionButton(
            { edit(Computer()) }, Modifier.align(Alignment.BottomEnd).safeDrawingPadding().padding(20.dp),
            shape = MaterialTheme.shapes.large, containerColor = MaterialTheme.colorScheme.primaryContainer,
            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
        ) {
            Icon(icon(R.drawable.ic_add), null, Modifier.padding(end = 10.dp))
            Text(stringResource(R.string.add))
        }
    }
    // Above the Add button, which stays where the thumb knows it.
    SnackbarHost(notes, Modifier.align(Alignment.BottomCenter).safeDrawingPadding().padding(bottom = if (list.isEmpty()) 0.dp else 84.dp))
}

class Actions(val connect: (Computer) -> Unit, val edit: (Computer) -> Unit, val copy: (Computer) -> Unit, val delete: (Computer) -> Unit)

@Composable
private fun Filled(list: List<Computer>, actions: Actions) {
    var wanted by rememberSaveable { mutableStateOf("") }
    val found = if (wanted.isBlank()) list else list.filter { c ->
        listOf(c.name, c.host, c.user).any { it.contains(wanted.trim(), ignoreCase = true) }
    }
    val safe = WindowInsets.safeDrawing.asPaddingValues()
    val way = LocalLayoutDirection.current
    LazyVerticalGrid(
        GridCells.Adaptive(320.dp), Modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            safe.calculateStartPadding(way) + 20.dp, safe.calculateTopPadding(), safe.calculateEndPadding(way) + 20.dp,
            safe.calculateBottomPadding() + 104.dp,
        ),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val whole: androidx.compose.foundation.lazy.grid.LazyGridItemSpanScope.() -> GridItemSpan = { GridItemSpan(maxLineSpan) }
        item("title", whole, "title") { Heading(if (low()) Modifier.padding(vertical = 12.dp) else Modifier.padding(top = 32.dp, bottom = 20.dp)) }
        if (list.size >= MANY) item("search", whole, "search") {
            Field(
                wanted, { wanted = it }, stringResource(R.string.search), Modifier.padding(bottom = 16.dp), plain = false,
                options = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Search),
                trailing = { Icon(icon(R.drawable.ic_search), null) },
            )
        }
        // The computer of last time, big: most days it is the one.
        val first = found.firstOrNull().takeIf { wanted.isBlank() }
        if (first != null) item("first", whole, "first") { LastComputer(first, actions, Modifier.padding(bottom = 12.dp)) }
        items(if (first == null) found else found.drop(1), { it.id }, contentType = { "row" }) {
            ComputerRow(it, actions, Modifier.animateItem(quick(), quick(), quick()))
        }
        if (found.isEmpty()) item("none", whole, "none") {
            Text(
                stringResource(R.string.none_found, wanted.trim()), Modifier.padding(vertical = 24.dp),
                MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyLarge,
            )
        }
    }
    // Rows pass under the status bar without mixing with its text.
    Spacer(Modifier.fillMaxWidth().windowInsetsTopHeight(WindowInsets.statusBars).background(MaterialTheme.colorScheme.background.copy(alpha = 0.92f)))
}

@Composable
private fun Heading(modifier: Modifier) =
    Text(stringResource(R.string.computers), modifier.semantics { heading() }, style = MaterialTheme.typography.displaySmall)

@Composable
private fun Empty(add: () -> Unit) = Column(
    Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp, vertical = 20.dp), horizontalAlignment = Alignment.CenterHorizontally,
) {
    Column(Modifier.weight(1f).widthIn(max = 420.dp).verticalScroll(rememberScrollState()), Arrangement.Center, Alignment.CenterHorizontally) {
        Breeze(MaterialTheme.colorScheme.primary, Modifier.size(112.dp, 74.dp))
        Spacer(Modifier.height(32.dp))
        Text(stringResource(R.string.empty), Modifier.semantics { heading() }, textAlign = TextAlign.Center, style = MaterialTheme.typography.headlineSmall)
        Text(
            stringResource(R.string.empty_help), Modifier.padding(top = 12.dp), MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyLarge,
        )
    }
    MainButton(stringResource(R.string.add), Modifier.widthIn(max = 420.dp).fillMaxWidth(), click = add)
}
