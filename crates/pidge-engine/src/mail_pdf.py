"""Turns page.html in the current folder into out.pdf.

Run by pidge with `python3 -I`. Pictures come from files pidge has put beside
the page (pictures.json: address to file and type); no other address is ever
opened, not on the network and not on this machine.
"""

import json
import logging
import pathlib

from PIL import Image
from weasyprint import HTML
from weasyprint.urls import URLFetcher, URLFetcherResponse, iri_to_uri

# What is wrong with a stranger's HTML is of no interest, and may quote it.
logging.getLogger("weasyprint").setLevel(logging.CRITICAL + 1)
# A small file can unpack to gigabytes. Pillow refuses twice this.
Image.MAX_IMAGE_PIXELS = 20_000_000

pictures = {
    iri_to_uri(p["url"]): p for p in json.loads(pathlib.Path("pictures.json").read_text("utf-8"))
}


class OnlyOurs(URLFetcher):
    def __init__(self):
        super().__init__(allowed_protocols={"data"}, allow_redirects=False)

    def fetch(self, url, headers=None):
        if url[:5].lower() == "data:":
            return super().fetch(url, headers)
        p = pictures.get(iri_to_uri(url))
        if p is None:
            raise ValueError("not a picture of this mail")
        body = pathlib.Path(p["file"]).read_bytes()
        return URLFetcherResponse(url, body, {"Content-Type": p["type"]})


HTML(string=pathlib.Path("page.html").read_text("utf-8"), url_fetcher=OnlyOurs()).write_pdf(
    "out.pdf", presentational_hints=True
)
