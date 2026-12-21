"""Lectores de datos; se ejecutan únicamente dentro del sandbox del extractor."""
import io
import posixpath
import sys
import zipfile
import xml.etree.ElementTree as ET

LIMIT = 256 * 1024
MARK = '\n[contenido recortado]\n'


def clipped(value, limit):
    data = value.encode('utf-8')
    if len(data) <= limit:
        return value
    return data[:max(0, limit - len(MARK.encode()))].decode('utf-8', 'ignore') + MARK


def extract(data, mode):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        if len(entries) > 10000 or sum(e.file_size for e in entries) > 64 * 1024 * 1024:
            raise ValueError()
        if len({e.filename for e in entries}) != len(entries):
            raise ValueError()

        def xml(name):
            raw = archive.read(name)
            # Rechazar también declaraciones en UTF-16; OOXML usa UTF-8.
            if b'\x00' in raw or b'<!DOCTYPE' in raw.upper() or b'<!ENTITY' in raw.upper():
                raise ValueError()
            return ET.fromstring(raw)

        def local(element):
            return element.tag.rsplit('}', 1)[-1]

        def strings(element):
            return ''.join(e.text or '' for e in element.iter() if local(e) == 't')

        if mode == 'docx':
            root = xml('word/document.xml')
            return clipped('\n'.join(strings(p) for p in root.iter() if local(p) == 'p'), LIMIT)

        shared = []
        if 'xl/sharedStrings.xml' in archive.namelist():
            shared = [strings(e) for e in xml('xl/sharedStrings.xml') if local(e) == 'si']
        relations = {}
        for rel in xml('xl/_rels/workbook.xml.rels'):
            if rel.get('TargetMode', '').lower() == 'external':
                continue
            target = rel.get('Target', '')
            if ':' in target or '\\' in target:
                continue
            path = posixpath.normpath(target.lstrip('/') if target.startswith('/') else 'xl/' + target)
            if path.startswith('xl/'):
                relations[rel.get('Id')] = path
        sheets = [e for e in xml('xl/workbook.xml').iter() if local(e) == 'sheet']
        if not sheets or len(sheets) > 1024:
            raise ValueError()
        quota = LIMIT // len(sheets)
        output = []
        for sheet in sheets:
            rid = next((v for k, v in sheet.attrib.items() if k.endswith('}id')), None)
            path = relations.get(rid)
            if not path:
                raise ValueError()
            lines = ['Hoja: ' + sheet.get('name', '') + '\n']
            size = len(lines[0].encode())
            cut = False
            root = xml(path)
            for row in root.iter():
                if local(row) != 'row':
                    continue
                cells = []
                for cell in row:
                    if local(cell) != 'c':
                        continue
                    values = {local(e): e for e in cell}
                    value = values.get('v')
                    value = value.text or '' if value is not None else ''
                    kind = cell.get('t')
                    if kind == 's':
                        value = shared[int(value)]
                    elif kind == 'inlineStr':
                        value = strings(cell)
                    formula = values.get('f')
                    if formula is not None:
                        value = '=' + (formula.text or '') + (' [valor: ' + value + ']' if value else '')
                    cells.append(cell.get('r', '?') + ': ' + value)
                line = 'Fila ' + row.get('r', '?') + ': ' + '\t'.join(cells) + '\n'
                if size + len(line.encode()) > quota:
                    remaining = max(0, quota - size)
                    lines.append(clipped(line, remaining))
                    cut = True
                    break
                lines.append(line)
                size += len(line.encode())
            content = ''.join(lines)
            if cut and MARK not in content:
                content += MARK
            output.append(clipped(content, quota))
        return ''.join(output)


try:
    result = extract(sys.stdin.buffer.read(10 * 1024 * 1024 + 1), sys.argv[1])
    sys.stdout.buffer.write(result.encode('utf-8'))
except Exception:
    # Nunca comunicar excepciones de librerías: pueden contener el documento.
    sys.exit(1)
